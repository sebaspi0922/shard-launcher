//! Interaction tests of the instance dialogs (fase 3): «Nueva instancia», «Cambiar versión»
//! and the trash. Real clicks and keyboard on the UI; what is requested from the core is
//! recorded (`fixtures::Recorder`) and the test delivers the results to the controller, as
//! the core would. Assertions are on what was requested and on the UI state, not on pixels.
//!
//! A single `#[test]`: Slint's test backend starts once per process. The same flow against
//! a real `lcore` is in `nucleo_dialogos.rs`.

mod comun;
use comun::click_y_settle as click;
use comun::*;

use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use shard_ui::change_version::ChangeVersion;
use shard_ui::controller::Controller;
use shard_ui::create_instance::CreateInstance;
use shard_ui::errors::Failure;
use shard_ui::fixtures::versions::{sample_loader_versions, sample_versions};
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::trash::Trash;
use shard_ui::upgrade::Upgrade;
use shard_ui::{
    AccountsState, ChangeVersionState, CreateInstanceState, InstanceState, InstanceTab, MainWindow,
    Route, SelectMenu, Tips, TrashState, UpgradePhase, UpgradeState,
};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model};

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    detail: Rc<InstanceDetail>,
    create: Rc<CreateInstance>,
    change: Rc<ChangeVersion>,
    trash: Rc<Trash>,
    upgrade: Rc<Upgrade>,
    rec: Recorder,
}

fn app(lang: &str) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(NoActions));
    ctl.set_instances(fixtures::sample_instances());
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let create = CreateInstance::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let trash = Trash::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    shard_ui::create_instance::dialog_hooks(&ctl, &create, &trash);
    let change = ChangeVersion::new(&ui, detail.clone(), Box::new(rec.clone()));
    let upgrade = Upgrade::new(&ui, detail.clone(), Box::new(rec.clone()));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    settle();
    App {
        ui,
        ctl,
        detail,
        create,
        change,
        trash,
        upgrade,
        rec,
    }
}

fn erase(ui: &MainWindow, n: usize) {
    for _ in 0..n {
        key(ui, Key::Backspace.into());
    }
    settle();
}

fn toast(ui: &MainWindow) -> String {
    ui.get_toast_message().to_string()
}

fn failure() -> Failure {
    Failure {
        kind: "network".into(),
        cause: None,
        message: "Sin conexión".into(),
        detail: "network: x".into(),
    }
}

fn version_ids(ui: &MainWindow) -> Vec<String> {
    ui.global::<CreateInstanceState>()
        .get_picker()
        .rows
        .iter()
        .map(|r| r.id.to_string())
        .collect()
}

fn crear_elige_version_loader_y_nombre() {
    let a = app("es");
    let st = a.ui.global::<CreateInstanceState>();
    // «Nueva instancia» in Instancias opens the dialog and requests the versions.
    click(&by_id(&a.ui, "new")[0]);
    assert!(st.get_open());
    assert_eq!(a.rec.take(), ["versions false"]);
    assert!(st.get_picker().loading);
    assert!(!st.get_can_create(), "sin versión no se crea");

    // The list arrives: the latest release is chosen and the name is suggested.
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    assert_eq!(st.get_picker().selected, "1.21.5");
    assert_eq!(st.get_name(), "Minecraft 1.21.5");
    assert!(st.get_can_create());
    assert_eq!(
        by_id(&a.ui, "version-tag").len(),
        1,
        "«Última» solo en 1.21.5"
    );

    // Fabric: it requests its versions and the name changes.
    click(&by_label(&a.ui, "Fabric"));
    assert_eq!(a.rec.take(), ["loader-versions fabric 1.21.5"]);
    assert_eq!(st.get_name(), "Fabric 1.21.5");
    assert_eq!(st.get_picker().lv_state, 1, "cargando");
    a.create
        .loader_versions_loaded("fabric", "1.21.5", Ok(sample_loader_versions()));
    settle();
    assert_eq!(st.get_picker().lv_state, 2);
    assert_eq!(st.get_picker().lv_label, "La más reciente");

    // Search «1.20» and pick 1.20.4 with the mouse.
    click(&by_id(&a.ui, "field-2")[0]);
    type_text(&a.ui, "1.20");
    assert_eq!(version_ids(&a.ui), ["1.20.6", "1.20.4", "1.20.1"]);
    click(&by_label(&a.ui, "1.20.4"));
    assert_eq!(st.get_picker().selected, "1.20.4");
    assert_eq!(st.get_name(), "Fabric 1.20.4");
    assert_eq!(a.rec.take(), ["loader-versions fabric 1.20.4"]);
    a.create
        .loader_versions_loaded("fabric", "1.20.4", Ok(sample_loader_versions()));
    settle();

    // Loader version from its menu.
    click(&by_id(&a.ui, "loader-version")[0]);
    assert!(a.ui.global::<SelectMenu>().get_open());
    click(&by_label(&a.ui, "0.16.12"));
    assert_eq!(st.get_picker().lv_label, "0.16.12");

    // A name typed by hand is no longer suggested.
    click(&by_id(&a.ui, "field")[0]);
    erase(&a.ui, 20);
    type_text(&a.ui, "Mi mundo");
    click(&by_label(&a.ui, "Quilt"));
    assert_eq!(st.get_name(), "Mi mundo");
    click(&by_label(&a.ui, "Fabric"));
    assert_eq!(
        st.get_picker().lv_label,
        "La más reciente",
        "otro loader vuelve a «la más reciente»"
    );
    click(&by_id(&a.ui, "loader-version")[0]);
    click(&by_label(&a.ui, "0.16.12"));
    a.rec.take();

    // Create: it fails and the error is shown; the second attempt works.
    click(&by_label(&a.ui, "Crear"));
    let first = a.rec.take();
    assert_eq!(first.len(), 1);
    assert!(
        first[0].starts_with("create Mi mundo|1.20.4|fabric|0.16.12 #"),
        "{first:?}"
    );
    assert!(st.get_busy() && !st.get_can_create());
    let attempt: u64 = first[0].rsplit('#').next().unwrap().parse().unwrap();
    a.create.created(attempt, Err(failure()));
    settle();
    assert!(!st.get_busy());
    assert_eq!(st.get_error(), "Sin conexión");
    click(&by_label(&a.ui, "Crear"));
    assert_eq!(a.rec.take().len(), 1);
    assert_eq!(st.get_error(), "", "el error se borra al reintentar");
    a.create
        .created(attempt, Ok(("mi-mundo".into(), "Mi mundo".into())));
    settle();

    // Cerrado, aviso y la instancia nueva abierta.
    assert!(!st.get_open());
    assert_eq!(toast(&a.ui), "Instancia «Mi mundo» creada");
    assert_eq!(a.detail.id().as_deref(), Some("mi-mundo"));
    assert_eq!(a.rec.take(), ["load-instance mi-mundo"]);
}

/// Another Minecraft version goes back to the latest of its loader, and the button says so even
/// after one was chosen in it.
fn la_version_del_loader_vuelve_a_la_mas_reciente() {
    let a = app("es");
    let st = a.ui.global::<CreateInstanceState>();
    a.ctl.new_instance();
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    st.invoke_select_loader("fabric".into());
    for mc in ["1.21.5", "1.21.4"] {
        st.invoke_select_version(mc.into());
        a.create
            .loader_versions_loaded("fabric", mc, Ok(sample_loader_versions()));
    }
    settle();
    let shows = |label: &'static str| {
        by_id(&a.ui, "loader-version")[0]
            .query_descendants()
            .match_accessible_label(label)
            .find_first()
            .is_some()
    };
    assert!(shows("La más reciente"));
    click(&by_id(&a.ui, "loader-version")[0]);
    click(&by_label(&a.ui, "0.16.12"));
    assert_eq!(st.get_picker().lv_value, "0.16.12");
    assert!(shows("0.16.12"));

    st.invoke_select_version("1.21.5".into());
    settle();
    assert_eq!(st.get_picker().lv_state, 2, "its list was already there");
    assert_eq!(st.get_picker().lv_value, "");
    assert!(shows("La más reciente") && !shows("0.16.12"));

    // «Snapshots» also ends up in another Minecraft version, by itself.
    st.invoke_select_version("1.21.4".into());
    st.invoke_select_loader_version("0.16.12".into());
    st.invoke_snapshots(true);
    a.create.versions_loaded(true, Ok(sample_versions(true)));
    let new = a.create.pending().unwrap();
    assert_eq!((new.mc.as_str(), new.loader_version), ("1.21.5", None));
}

fn crear_valida_el_nombre_snapshots_y_cancelar() {
    let a = app("es");
    let st = a.ui.global::<CreateInstanceState>();
    // Also from Inicio.
    a.ctl.new_instance();
    settle();
    assert!(st.get_open());
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    a.rec.take();

    // Empty name: «Crear» requests nothing and shows a notice.
    click(&by_id(&a.ui, "field")[0]);
    erase(&a.ui, 30);
    assert_eq!(st.get_name_error(), "", "el aviso sale al pulsar «Crear»");
    click(&by_label(&a.ui, "Crear"));
    assert!(a.rec.take().is_empty());
    assert_eq!(st.get_name_error(), "Ponle un nombre.");
    type_text(&a.ui, "   ");
    click(&by_label(&a.ui, "Crear"));
    assert!(a.rec.take().is_empty(), "solo espacios tampoco");
    type_text(&a.ui, "x");
    assert_eq!(st.get_name_error(), "");

    // Snapshots: another list; until it arrives there is no version chosen.
    click(&by_id(&a.ui, "snapshots")[0]);
    assert_eq!(a.rec.take(), ["versions true"]);
    assert!(st.get_picker().snapshots);
    assert!(!st.get_can_create());
    a.create.versions_loaded(true, Ok(sample_versions(true)));
    settle();
    assert_eq!(version_ids(&a.ui)[0], "25w14a");
    assert_eq!(
        st.get_picker().selected,
        "1.21.5",
        "la última release, no la snapshot"
    );
    // Volver a releases no vuelve a pedir la lista.
    click(&by_id(&a.ui, "snapshots")[0]);
    assert!(a.rec.take().is_empty());
    assert!(st.get_can_create());

    // Error reading versions (new dialog: the list is requested again): it is shown and there
    // is no version.
    click(&by_label(&a.ui, "Cancelar"));
    a.ctl.new_instance();
    settle();
    assert_eq!(a.rec.take(), ["versions false"]);
    a.create.versions_loaded(false, Err(failure()));
    settle();
    assert_eq!(st.get_picker().error, "Sin conexión");
    assert!(!st.get_can_create());

    // Cancel closes; a late result no longer touches anything.
    click(&by_label(&a.ui, "Cancelar"));
    assert!(!st.get_open());
    a.create.created(1, Ok(("x".into(), "x".into())));
    settle();
    assert_eq!(toast(&a.ui), "");
    assert_eq!(a.detail.id(), None);
}

/// The answer to a request from a dialog that was closed and opened again does not reach the
/// new one: a late error neither covers the versions while they load nor after they arrive.
fn crear_descarta_respuestas_de_un_dialogo_cerrado() {
    let a = app("es");
    let st = a.ui.global::<CreateInstanceState>();
    click(&by_id(&a.ui, "new")[0]);
    assert_eq!(a.rec.take(), ["versions false"]);
    let closed = a.create.attempt();
    click(&by_label(&a.ui, "Cancelar"));
    click(&by_id(&a.ui, "new")[0]);
    assert_eq!(a.rec.take(), ["versions false"]);
    let open = a.create.attempt();
    assert_ne!(closed, open);

    a.create
        .answer(closed, |c| c.versions_loaded(false, Err(failure())));
    settle();
    assert_eq!(st.get_picker().error, "", "an old error while loading");
    assert!(st.get_picker().loading);

    a.create.answer(open, |c| {
        c.versions_loaded(false, Ok(sample_versions(false)))
    });
    settle();
    assert_eq!(st.get_picker().selected, "1.21.5");
    a.create
        .answer(closed, |c| c.versions_loaded(false, Err(failure())));
    settle();
    assert_eq!(st.get_picker().error, "", "an old error over the versions");
    assert_eq!(st.get_picker().selected, "1.21.5");
    click(&by_label(&a.ui, "Cancelar"));
}

/// The lines of «Cambiar versión» that warn about what the chosen change does.
fn avisos(ui: &MainWindow) -> Vec<String> {
    by_id(ui, "warning")
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect()
}

/// Each line only with the change it is about.
fn cambiar_version_avisa_solo_si_aplica() {
    const MUNDOS: &str = "Bajar de versión puede estropear los mundos.";
    const MODS: &str = "Tus mods se quedan, pero pueden no cargar con el nuevo loader.";
    let a = app("es");
    a.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
    let current = shard_ui::change_version::Current::from_detail(&a.detail.detail().unwrap());
    a.change.open(current);
    a.change.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    assert!(avisos(&a.ui).is_empty(), "sin cambios");
    let st = a.ui.global::<ChangeVersionState>();
    st.invoke_select_version("1.21.5".into());
    assert!(avisos(&a.ui).is_empty(), "subir de versión");
    st.invoke_select_version("1.21.3".into());
    assert_eq!(avisos(&a.ui), [MUNDOS]);
    st.invoke_select_loader("neoforge".into());
    assert_eq!(avisos(&a.ui), [MUNDOS, MODS]);
    st.invoke_select_version("1.21.4".into());
    assert_eq!(avisos(&a.ui), [MODS]);
    st.invoke_select_loader("quilt".into());
    assert!(avisos(&a.ui).is_empty(), "Quilt carga los de Fabric");
    st.invoke_select_loader("vanilla".into());
    assert_eq!(
        avisos(&a.ui),
        ["Tus mods se quedan, pero Vanilla no los carga."]
    );
    st.invoke_select_loader("fabric".into());
    st.invoke_snapshots(true);
    a.change.versions_loaded(true, Ok(sample_versions(true)));
    st.invoke_select_version("25w14a".into());
    assert!(avisos(&a.ui).is_empty(), "subir a una snapshot");
}

/// An app with the detail of an instance loaded.
fn with_detail() -> App {
    let a = app("es");
    a.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
    a.rec.take();
    a
}

fn labels(ui: &MainWindow, id: &str) -> Vec<String> {
    by_id(ui, id)
        .iter()
        .map(|e| e.accessible_label().unwrap().to_string())
        .collect()
}

/// The button leaves the rest of its row to the text: it takes its own, 16 px on each side and its
/// `icon`.
fn as_wide_as_its_text(ui: &MainWindow, label: &str, icon: f32) {
    let mut widths: Vec<f32> = (all_by_label(ui, label).iter())
        .map(|e| e.size().width)
        .collect();
    widths.sort_by(f32::total_cmp);
    let [text, button] = widths[..] else {
        panic!("a button and its text: {widths:?}");
    };
    assert!(button <= text + 32.0 + icon + 1.0, "{button} for {text}");
}

/// «Cambiar versión» still changes only the version, and says that there is a way with the mods.
fn going_up_with_mods_offers_the_other_way() {
    let a = with_detail();
    let st = a.ui.global::<ChangeVersionState>();
    click(&by_label(&a.ui, "Más opciones"));
    click(&by_label(&a.ui, "Cambiar versión"));
    a.change.versions_loaded(false, Ok(sample_versions(false)));
    st.invoke_select_version("1.21.5".into());
    settle();
    assert!(by_id(&a.ui, "with-mods").is_empty(), "without mods");
    a.change.mods_read(true);
    settle();
    assert_eq!(by_id(&a.ui, "with-mods").len(), 1);
    as_wide_as_its_text(&a.ui, "Actualizar también los mods", 0.0);
    assert!(st.get_can_apply(), "the other way is still there");
    st.invoke_select_version("1.21.3".into());
    settle();
    assert!(by_id(&a.ui, "with-mods").is_empty(), "an older one");
    st.invoke_select_version("1.21.5".into());
    settle();
    a.rec.take();
    click(&by_id(&a.ui, "with-mods")[0]);
    assert!(!st.get_open());
    assert!(a.upgrade.is_open());
    let req = a.rec.take();
    assert_eq!(req.len(), 1, "{req:?}");
    assert!(
        req[0].starts_with("upgrade-plan survival-amigos 1.21.5 #"),
        "{req:?}"
    );
}

/// The button is there only if there is something to upgrade; with everything ready, one press does it.
fn upgrade_with_everything_ready() {
    let a = with_detail();
    let st = a.ui.global::<UpgradeState>();
    assert!(by_id(&a.ui, "upgrade").is_empty());
    a.detail.upgrade_checked("another", "1.21.8");
    settle();
    assert!(by_id(&a.ui, "upgrade").is_empty(), "of another instance");
    a.detail.upgrade_checked("survival-amigos", "1.21.8");
    settle();
    as_wide_as_its_text(&a.ui, "Actualizar a la nueva versión", 18.0 + 8.0);
    click(&by_label(&a.ui, "Actualizar a la nueva versión"));
    assert_eq!(st.get_phase(), UpgradePhase::Planning);
    assert!(a.rec.take()[0].starts_with("upgrade-plan survival-amigos - #"));

    a.upgrade.planned(Ok(fixtures::upgrade::ready()));
    settle();
    assert_eq!(labels(&a.ui, "upgrade-verdict"), ["Todo está listo."]);
    assert!(by_id(&a.ui, "upgrade-missing").is_empty());
    assert_eq!(
        labels(&a.ui, "upgrade-summary"),
        [
            "30 se actualizan, 1 nuevo, 1 se quita",
            "3 se actualizan, 1 se quita"
        ]
    );
    // What is ready is only counted, until it is asked for.
    assert!(by_id(&a.ui, "upgrade-row").is_empty());
    click(&by_id(&a.ui, "upgrade-more")[1]);
    assert_eq!(by_id(&a.ui, "upgrade-row").len(), 4);

    click(&by_label(&a.ui, "Actualizar"));
    assert_eq!(st.get_phase(), UpgradePhase::Working);
    let req = a.rec.take();
    assert!(
        req[0].starts_with("upgrade survival-amigos|Antes de cambiar desde 1.21.4 · Fabric #"),
        "{req:?}"
    );
    key(&a.ui, Key::Escape.into());
    settle();
    assert!(a.upgrade.is_open(), "Esc does not leave it alone halfway");
    a.upgrade.progress("upgrade", 5, 10);
    settle();
    assert_eq!(st.get_status(), "Descargando: 5 de 10");
    assert_eq!(st.get_progress(), 0.5);

    a.upgrade.applied(Ok(()));
    settle();
    assert_eq!(st.get_phase(), UpgradePhase::Done);
    assert_eq!(
        labels(&a.ui, "upgrade-verdict"),
        ["«Survival con amigos» ya está en 1.21.8 · Fabric."]
    );
    assert_eq!(a.rec.take(), ["load-instance survival-amigos"]);
    assert_eq!(a.ui.global::<InstanceState>().get_upgrade_to(), "");
    // The way back.
    click(&by_label(&a.ui, "Ver copias"));
    assert!(!a.upgrade.is_open());
    assert_eq!(a.detail.tab(), InstanceTab::Backups);
}

fn upgrade_with_missing_mods_says_what_it_leaves_off() {
    let a = with_detail();
    a.detail.upgrade(None);
    a.upgrade.planned(Ok(fixtures::upgrade::missing()));
    settle();
    a.rec.take();
    assert_eq!(labels(&a.ui, "upgrade-verdict"), ["Faltan 2 mods."]);
    assert_eq!(
        labels(&a.ui, "upgrade-missing"),
        ["Xaero's Minimap", "AppleSkin"]
    );
    click(&by_label(&a.ui, "Esperar"));
    assert!(!a.upgrade.is_open());
    assert!(a.rec.take().is_empty(), "nothing is done");

    a.detail.upgrade(None);
    a.upgrade.planned(Ok(fixtures::upgrade::missing()));
    settle();
    a.rec.take();
    click(&by_label(&a.ui, "Seguir con 2 apagados"));
    assert!(a.rec.take()[0].starts_with("upgrade survival-amigos|"));
    a.upgrade.applied(Ok(()));
    settle();
    let advice = labels(&a.ui, "upgrade-advice");
    assert!(
        advice[0].starts_with("2 mods quedaron apagados."),
        "{advice:?}"
    );
}

fn upgrade_recommends_what_a_late_pack_does_have() {
    let a = with_detail();
    a.detail.upgrade(None);
    a.upgrade.planned(Ok(fixtures::upgrade::pack_late()));
    settle();
    a.rec.take();
    assert_eq!(
        labels(&a.ui, "upgrade-verdict"),
        ["Fabulously Optimized todavía no tiene versión para Minecraft 1.21.8."]
    );
    // The main button goes to the one that the pack does have; one can still wait or go on.
    assert_eq!(labels(&a.ui, "filled"), ["Pasar a Minecraft 1.21.6"]);
    assert_eq!(labels(&a.ui, "cancel"), ["Esperar"]);
    assert_eq!(labels(&a.ui, "upgrade-go-on"), ["Seguir con 4 apagados"]);
    click(&by_label(&a.ui, "Pasar a Minecraft 1.21.6"));
    let req = a.rec.take();
    assert!(
        req[0].starts_with("upgrade-plan survival-amigos 1.21.6 #"),
        "{req:?}"
    );

    // Without one in between, the main button waits.
    let mut plan = fixtures::upgrade::pack_late();
    plan.pack.as_mut().unwrap().newest_mc = None;
    a.upgrade.planned(Ok(plan));
    settle();
    assert_eq!(labels(&a.ui, "filled"), ["Esperar"]);
    click(&by_label(&a.ui, "Esperar"));
    assert!(!a.upgrade.is_open());
}

fn upgrade_cancels_and_tells_what_happened() {
    let a = with_detail();
    let st = a.ui.global::<UpgradeState>();
    let start = || {
        a.detail.upgrade(None);
        a.upgrade.planned(Ok(fixtures::upgrade::ready()));
        settle();
        click(&by_label(&a.ui, "Actualizar"));
        a.rec.take();
        click(&by_label(&a.ui, "Cancelar"));
        assert!(a.rec.take()[0].starts_with("upgrade-stop survival-amigos #"));
        assert!(st.get_cancelling() && a.upgrade.is_open());
    };
    start();
    a.upgrade.stopped(false);
    settle();
    assert!(!a.upgrade.is_open());
    assert_eq!(
        toast(&a.ui),
        "Actualización cancelada. La instancia sigue como estaba."
    );
    // Too late: it does not say that nothing changed.
    start();
    a.upgrade.stopped(true);
    settle();
    assert_eq!(st.get_phase(), UpgradePhase::Done);
    click(&by_label(&a.ui, "Cerrar"));

    // The plan of a dialog that was closed does not reach the next one.
    a.detail.upgrade(None);
    let closed = a.upgrade.attempt();
    settle();
    click(&by_label(&a.ui, "Cancelar"));
    a.detail.upgrade(None);
    a.upgrade
        .answer(closed, |u| u.planned(Ok(fixtures::upgrade::ready())));
    assert_eq!(st.get_phase(), UpgradePhase::Planning);
    a.upgrade.planned(Err(failure()));
    settle();
    assert_eq!(st.get_error(), "Sin conexión");
    a.rec.take();
    click(&by_label(&a.ui, "Reintentar"));
    assert!(a.rec.take()[0].starts_with("upgrade-plan survival-amigos - #"));
}

/// Nothing that was not shown is done: there is another plan, and it waits for the person.
fn upgrade_shows_another_plan_if_the_instance_changed() {
    let a = with_detail();
    let st = a.ui.global::<UpgradeState>();
    a.detail.upgrade(None);
    a.upgrade.planned(Ok(fixtures::upgrade::ready()));
    settle();
    click(&by_label(&a.ui, "Actualizar"));
    a.rec.take();
    a.upgrade.applied(Err((failure(), true)));
    assert_eq!(st.get_phase(), UpgradePhase::Planning);
    assert!(a.rec.take()[0].starts_with("upgrade-plan survival-amigos - #"));
    a.upgrade.planned(Ok(fixtures::upgrade::missing()));
    settle();
    assert_eq!(st.get_phase(), UpgradePhase::Plan);
    assert_eq!(st.get_error(), "Sin conexión", "why it is another one");
    assert_eq!(by_id(&a.ui, "upgrade-missing").len(), 2);
}

/// With both lists open, the buttons are still inside the window.
fn upgrade_fits_in_the_smallest_window() {
    let a = with_detail();
    // The app shrinks its content in a small window: these pixels are 960 × 600 of its units.
    let sf = a.ui.window().scale_factor();
    a.ui.window()
        .dispatch_event(slint::platform::WindowEvent::Resized {
            size: slint::LogicalSize::new(768.0 / sf, 480.0 / sf),
        });
    settle();
    let height = 480.0 / a.ui.window().scale_factor();
    assert!((height - 600.0).abs() < 0.5, "logical height {height}");
    a.detail.upgrade(None);
    a.upgrade.planned(Ok(fixtures::upgrade::pack_late()));
    settle();
    click(&by_id(&a.ui, "upgrade-more")[0]);
    for id in ["filled", "upgrade-go-on"] {
        let button = &by_id(&a.ui, id)[0];
        let bottom = button.absolute_position().y + button.size().height;
        assert!(bottom <= height, "{id} ends at {bottom}");
    }
}

fn cambiar_version_con_y_sin_copia() {
    let a = app("es");
    let st = a.ui.global::<ChangeVersionState>();
    a.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
    a.rec.take();

    // Menu «Más opciones» → «Cambiar versión».
    click(&by_label(&a.ui, "Más opciones"));
    click(&by_label(&a.ui, "Cambiar versión"));
    assert!(st.get_open());
    assert_eq!(
        a.rec.take(),
        ["versions false", "loader-versions fabric 1.21.4"]
    );
    assert_eq!(st.get_current(), "1.21.4 · Fabric 0.16.10");
    assert!(st.get_backup(), "copia activada por defecto");
    assert!(
        !st.get_changed() && !st.get_can_apply(),
        "sin cambios no se aplica"
    );
    a.change.versions_loaded(false, Ok(sample_versions(false)));
    a.change
        .loader_versions_loaded("fabric", "1.21.4", Ok(sample_loader_versions()));
    settle();
    assert_eq!(st.get_picker().selected, "1.21.4");
    assert_eq!(st.get_picker().lv_label, "0.16.10");

    // The version it already has, and the arrows down to another loader and back: no change.
    st.invoke_select_version("1.21.4".into());
    assert!(!st.get_changed(), "{}", st.get_picker().lv_label);
    st.invoke_select_loader("quilt".into());
    assert!(st.get_changed());
    st.invoke_select_loader("fabric".into());
    settle();
    assert!(!st.get_changed() && !st.get_can_apply());
    assert_eq!(st.get_picker().lv_label, "0.16.10");
    a.rec.take();

    // NeoForge: there is a change and it shows where to.
    click(&by_label(&a.ui, "NeoForge"));
    assert!(st.get_changed() && st.get_can_apply());
    assert_eq!(st.get_target(), "1.21.4 · NeoForge");
    assert_eq!(a.rec.take(), ["loader-versions neoforge 1.21.4"]);

    // With a previous backup (label with the previous version).
    click(&by_label(&a.ui, "Cambiar versión"));
    let req = a.rec.take();
    assert_eq!(req.len(), 1);
    assert!(
        req[0].starts_with(
            "change survival-amigos|1.21.4|neoforge|-|Antes de cambiar desde 1.21.4 · Fabric #"
        ),
        "{req:?}"
    );
    assert!(st.get_busy() && !st.get_can_apply());
    let attempt: u64 = req[0].rsplit('#').next().unwrap().parse().unwrap();
    a.change.done(attempt, Err(failure()));
    settle();
    assert_eq!(st.get_error(), "Sin conexión");
    assert!(!st.get_busy());

    // Without a backup (click on «Hacer una copia antes»).
    click(&by_label(&a.ui, "Hacer una copia antes"));
    assert!(!st.get_backup());
    click(&by_label(&a.ui, "Cambiar versión"));
    let req = a.rec.take();
    assert!(
        req[0].starts_with("change survival-amigos|1.21.4|neoforge|-|- #"),
        "{req:?}"
    );
    a.change
        .done(attempt, Ok(("1.21.4".into(), "neoforge".into())));
    settle();
    assert!(!st.get_open());
    assert_eq!(toast(&a.ui), "Versión cambiada a 1.21.4 · NeoForge");
    assert_eq!(
        a.rec.take(),
        ["load-instance survival-amigos"],
        "el detalle se recarga"
    );

    // Vanilla does not store a loader version.
    a.change
        .open(shard_ui::change_version::Current::from_detail(
            &a.detail.detail().unwrap(),
        ));
    settle();
    a.rec.take();
    click(&by_label(&a.ui, "Vanilla"));
    click(&by_label(&a.ui, "Hacer una copia antes"));
    click(&by_label(&a.ui, "Cambiar versión"));
    let req = a.rec.take();
    assert!(
        req[0].starts_with("change survival-amigos|1.21.4|vanilla|-|- #"),
        "{req:?}"
    );
    click(&by_label(&a.ui, "Cancelar"));
    assert!(
        st.get_open(),
        "mientras cambia, «Cancelar» está desactivado"
    );
}

/// The official list has answered that the loader has nothing for that Minecraft: no instance is
/// made, or changed, that can never open. Without a network it is not known, so it does not block.
fn a_loader_without_versions_is_not_created_nor_changed_to() {
    let a = app("es");
    let st = a.ui.global::<CreateInstanceState>();
    click(&by_id(&a.ui, "new")[0]);
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    st.invoke_select_version("1.20.4".into());
    click(&by_label(&a.ui, "Fabric"));
    let answer = |r| {
        a.create.loader_versions_loaded("fabric", "1.20.4", r);
        settle();
        st.get_can_create()
    };
    assert!(answer(Err(failure())), "without a network it is not known");
    let creates = answer(Ok(vec![]));
    assert_eq!(
        st.get_picker().lv_state,
        3,
        "the dialog says there are none"
    );
    click(&by_label(&a.ui, "Vanilla"));
    assert!(st.get_can_create(), "another loader can be created");
    click(&by_label(&a.ui, "Fabric"));
    a.rec.take();
    click(&by_label(&a.ui, "Crear"));
    let asked = a.rec.take();
    a.create.close();

    let ch = a.ui.global::<ChangeVersionState>();
    a.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
    click(&by_label(&a.ui, "Más opciones"));
    click(&by_label(&a.ui, "Cambiar versión"));
    a.change.versions_loaded(false, Ok(sample_versions(false)));
    settle();
    click(&by_label(&a.ui, "NeoForge"));
    let answer = |r| {
        a.change.loader_versions_loaded("neoforge", "1.21.4", r);
        settle();
        (ch.get_can_apply(), a.change.pending().is_some())
    };
    assert_eq!(answer(Err(failure())), (true, true));
    let applies = answer(Ok(vec![]));
    a.change.close();
    assert_eq!(
        (creates, asked, applies),
        (false, vec![], (false, false)),
        "(Create enabled, what it asked for, Change enabled and what it would ask for)"
    );
}

fn hay(ui: &MainWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_some()
}

/// «Actualizar loader» (Sebas's decision of 16 Dec, point 2): only with a stable version
/// newer than the pinned one, with a previous backup, and it reports the result.
fn actualizar_loader_desde_el_menu() {
    let a = app("es");
    let st = a.ui.global::<InstanceState>();
    a.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    a.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    settle();
    a.rec.take();

    // Without a newer stable version it is not offered.
    click(&by_label(&a.ui, "Más opciones"));
    assert!(st.get_menu_open());
    assert!(!hay(&a.ui, "Actualizar loader a 0.17.0"));
    st.set_menu_open(false);

    // The one from another instance does not count; the one from this instance does.
    a.detail.loader_checked("create-aeronautica", "47.4.0");
    a.detail.loader_checked("survival-amigos", "0.17.0");
    click(&by_label(&a.ui, "Más opciones"));
    assert!(!hay(&a.ui, "Actualizar loader a 47.4.0"));
    click(&by_label(&a.ui, "Actualizar loader a 0.17.0"));
    assert!(!st.get_menu_open());
    assert_eq!(
        a.rec.take(),
        ["update-loader survival-amigos|Antes de cambiar desde 1.21.4 · Fabric 0.16.10"]
    );
    // The page can be read again meanwhile (the end of another game, a change from the CLI).
    a.detail.loader_checked("survival-amigos", "0.17.0");
    click(&by_label(&a.ui, "Más opciones"));
    assert!(
        !hay(&a.ui, "Actualizar loader a 0.17.0"),
        "mientras se actualiza no se pide otra vez"
    );
    st.set_menu_open(false);
    // Opening Settings meanwhile reads the instance again, which still has the old loader.
    a.detail.loader_checked("survival-amigos", "0.17.0");
    click(&by_label(&a.ui, "Más opciones"));
    assert!(
        !hay(&a.ui, "Actualizar loader a 0.17.0"),
        "it can be asked for twice after opening Settings"
    );
    st.set_menu_open(false);

    // It fails (e.g. with the game open): the reason is reported.
    a.detail.loader_updated("survival-amigos", Err(failure()));
    settle();
    assert_eq!(toast(&a.ui), "Sin conexión");
    assert!(a.ui.get_toast_error());
    // From then on it can be offered again.
    a.detail.loader_checked("survival-amigos", "0.17.0");
    assert_eq!(st.get_loader_update(), "0.17.0");
    // The detail is read again, which offers it again: it can be retried.
    assert_eq!(a.rec.take(), ["load-instance survival-amigos"]);

    // It works: notice, and the detail is reloaded.
    a.detail
        .loader_updated("survival-amigos", Ok("0.17.0".into()));
    settle();
    assert_eq!(toast(&a.ui), "Loader actualizado a 0.17.0");
    assert_eq!(a.rec.take(), ["load-instance survival-amigos"]);

    // In English.
    let en = app("en");
    en.detail
        .open("survival-amigos", Some(InstanceTab::Settings));
    en.detail.loaded(
        "survival-amigos",
        Ok(fixtures::detail::sample_detail("survival-amigos").unwrap()),
    );
    en.detail.loader_checked("survival-amigos", "0.17.0");
    settle();
    click(&by_label(&en.ui, "More options"));
    click(&by_label(&en.ui, "Update loader to 0.17.0"));
    assert_eq!(
        en.rec.take().last().unwrap(),
        "update-loader survival-amigos|Before changing from 1.21.4 · Fabric 0.16.10"
    );
    en.detail
        .loader_updated("survival-amigos", Ok("0.17.0".into()));
    settle();
    assert_eq!(toast(&en.ui), "Loader updated to 0.17.0");
}

fn papelera_recuperar_borrar_y_vaciar() {
    let a = app("en");
    let st = a.ui.global::<TrashState>();
    click(&by_id(&a.ui, "trash")[0]);
    assert!(st.get_open());
    assert_eq!(st.get_state(), 0, "cargando");
    assert_eq!(a.rec.take(), ["trash"]);
    let list = fixtures::trash::sample_trash();
    a.trash.listed(Ok(list.clone()));
    settle();
    assert_eq!(st.get_state(), 2);
    let left: Vec<i32> = st.get_items().iter().map(|i| i.days_left).collect();
    assert_eq!(left, [28, 11]);
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, "deleted in 28 days")
            .next()
            .is_some()
    );

    // Delete one: asks for confirmation; cancel does not delete.
    click(&by_id(&a.ui, "trash-purge")[0]);
    assert!(st.get_confirm_open());
    assert_eq!(st.get_confirm_name(), "Pruebas viejas");
    click(&by_label(&a.ui, "Cancel"));
    assert!(!st.get_confirm_open());
    assert!(a.rec.take().is_empty());
    click(&by_id(&a.ui, "trash-purge")[0]);
    click(
        &by_id(&a.ui, "confirm-purge")[0]
            .query_descendants()
            .match_accessible_label("Delete forever")
            .find_first()
            .unwrap(),
    );
    assert_eq!(a.rec.take(), [format!("purge {}", list[0].trash_id)]);
    assert!(st.get_busy());
    assert!(st.get_items().row_data(0).unwrap().busy && !st.get_items().row_data(1).unwrap().busy);
    a.trash.purged(Ok(()));
    settle();
    assert_eq!(a.rec.take(), ["trash"], "vuelve a leer la papelera");
    a.trash.listed(Ok(list[1..].to_vec()));
    settle();
    assert_eq!(st.get_items().row_count(), 1);

    // Empty: confirmation with the count.
    a.trash.listed(Ok(list.clone()));
    settle();
    click(&by_label(&a.ui, "Empty trash"));
    assert!(st.get_confirm_open());
    assert_eq!(
        (st.get_confirm_name().as_str(), st.get_confirm_count()),
        ("", 2)
    );
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, "Delete 2 instances forever?")
            .next()
            .is_some()
    );
    click(
        &by_id(&a.ui, "confirm-purge")[0]
            .query_descendants()
            .match_accessible_label("Delete forever")
            .find_first()
            .unwrap(),
    );
    assert_eq!(
        a.rec.take(),
        [format!("purge {},{}", list[0].trash_id, list[1].trash_id)]
    );
    a.trash.purged(Err(failure()));
    settle();
    assert_eq!(toast(&a.ui), "Sin conexión");
    a.rec.take();
    a.trash.listed(Ok(vec![]));
    settle();
    assert_eq!(st.get_state(), 1, "vacía");
    assert!(
        ElementHandle::find_by_accessible_label(&a.ui, "Empty trash")
            .next()
            .is_none(),
        "sin «Vaciar» si no hay nada"
    );

    // Recover: notice, it closes and opens the instance.
    a.trash.listed(Ok(list.clone()));
    settle();
    click(&by_id(&a.ui, "outlined")[1]);
    assert_eq!(a.rec.take(), [format!("restore {}", list[1].trash_id)]);
    assert!(st.get_items().row_data(1).unwrap().busy);
    click(&by_id(&a.ui, "outlined")[0]);
    assert!(a.rec.take().is_empty(), "una cosa a la vez");
    a.trash.restored(Err(failure()));
    settle();
    assert!(st.get_open() && !st.get_busy());
    click(&by_id(&a.ui, "outlined")[1]);
    a.rec.take();
    a.trash
        .restored(Ok(("hardcore-1".into(), "Hardcore 1".into())));
    settle();
    assert!(!st.get_open());
    assert_eq!(toast(&a.ui), "“Hardcore 1” restored");
    assert_eq!(a.detail.id().as_deref(), Some("hardcore-1"));
    let _ = &a.ctl;
}

/// Recovering fails if the instance is no longer in the trash (the CLI took it out): the list is
/// read again, as after a failed «Borrar para siempre».
fn a_failed_restore_reads_the_trash_again() {
    let a = app("es");
    a.trash.open();
    a.trash.listed(Ok(fixtures::trash::sample_trash()));
    settle();
    click(&by_id(&a.ui, "outlined")[0]);
    a.rec.take();
    a.trash.restored(Err(failure()));
    assert_eq!(a.rec.take(), ["trash"]);
}

/// The trash says of each edition the same as the other lists, and the confirmation does not
/// promise to delete the worlds of Bedrock, which are not in the trash.
fn papelera_de_las_tres_ediciones() {
    let a = app("es");
    a.ctl.set_instances(mixta());
    let st = a.ui.global::<TrashState>();
    a.trash.open();
    let list = papelera_mixta();
    a.trash.listed(Ok(list.clone()));
    settle();
    for label in [
        "se borra en 27 días",
        "se borra en 2 días",
        "se borra al volver a abrir Shard",
    ] {
        assert!(hay(&a.ui, label), "no está «{label}»");
    }
    let rows: Vec<_> = st
        .get_items()
        .iter()
        .map(|i| (i.edition.to_string(), i.meta.to_string()))
        .collect();
    assert_eq!(
        rows,
        [
            ("java", "1.20.1 · Forge"),
            ("horizon", "26.3 · nightly 2026-12-13"),
            ("bedrock", "BedrockOnLinux"),
        ]
        .map(|(e, m)| (e.to_owned(), m.to_owned()))
    );

    let java = "Se borran sus mundos, mods y copias de seguridad. No se puede deshacer.";
    let bedrock = "Los mundos y packs de Bedrock no se tocan: están en la carpeta del juego.";
    let only_bedrock = format!("No se puede deshacer. {bedrock}");
    let mixed = format!("{java} {bedrock}");
    let confirms = |row: Option<usize>, kind: i32, body: &str| {
        match row {
            Some(i) => st.invoke_ask_purge(list[i].trash_id.as_str().into()),
            None => st.invoke_ask_empty(),
        }
        settle();
        assert_eq!(st.get_confirm_bedrock(), kind, "{row:?}");
        assert!(hay(&a.ui, body), "{row:?}: no dice «{body}»");
        st.invoke_cancel_confirm();
        settle();
    };
    confirms(Some(2), 2, &only_bedrock);
    confirms(Some(1), 0, java);
    confirms(None, 1, &mixed);

    // A name that does not fit pushes nothing out of its place. All of them are overdue: the
    // longest date.
    let mut long = list;
    let (name, overdue) = ("Expedición".repeat(12), long[2].deleted_at);
    for t in &mut long {
        t.instance.name = name.clone();
        t.deleted_at = overdue;
    }
    a.trash.listed(Ok(long));
    settle();
    let edges = |id: &str| -> Vec<(f32, f32)> {
        by_id(&a.ui, id)
            .iter()
            .map(|e| {
                let x = e.absolute_position().x;
                (x, x + e.size().width)
            })
            .collect()
    };
    let dialog = edges("dialog")[0];
    let (left, purge, restore) = (
        edges("trash-left"),
        edges("trash-purge"),
        edges("trash-restore"),
    );
    assert_eq!((left.len(), purge.len(), restore.len()), (3, 3, 3));
    for i in 0..3 {
        assert!(left[i].1 <= purge[i].0, "fila {i}: {left:?} {purge:?}");
        assert!(restore[i].1 <= dialog.1, "fila {i}: {restore:?}");
    }

    // The tooltip has all that is cut: of the Horizon one, its nightly too.
    for (i, tip) in [
        (0, name.clone()),
        (1, format!("{name} · 26.3 · nightly 2026-12-13")),
    ] {
        let p = by_id(&a.ui, "trash-left")[i].absolute_position();
        a.ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(p.x, p.y),
        });
        settle();
        let tips = a.ui.global::<Tips>();
        assert!(tips.get_shown());
        assert_eq!(tips.get_text(), tip.as_str(), "fila {i}");
    }
}

/// The tooltip of a button goes away with its dialog.
fn the_tooltip_goes_away_with_its_dialog() {
    let a = app("es");
    a.trash.open();
    a.trash.listed(Ok(fixtures::trash::sample_trash()));
    settle();
    let button = by_id(&a.ui, "trash-purge").remove(0);
    let (p, s) = (button.absolute_position(), button.size());
    let point = |x: f32, y: f32| {
        a.ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, y),
        });
        settle();
        slint::platform::update_timers_and_animations();
    };
    point(p.x + s.width / 2.0, p.y + s.height / 2.0);
    let tips = a.ui.global::<Tips>();
    assert!(tips.get_shown());
    assert_eq!(tips.get_text(), "Borrar para siempre");
    teclado::esc(&a.ui);
    assert!(!a.ui.global::<TrashState>().get_open());
    // An empty spot of the page.
    point(1000.0, 780.0);
    assert!(
        !tips.get_shown(),
        "«{}» stays without its button",
        tips.get_text()
    );
}

/// While an instance is recovered its buttons are off and the pointer is on its row, which shows
/// the whole name. That tooltip goes away with the trash too.
fn the_tooltip_of_a_row_goes_away_with_the_trash() {
    let a = app("es");
    a.trash.open();
    let mut list = fixtures::trash::sample_trash();
    list[0].instance.name = "Expedición".repeat(12);
    a.trash.listed(Ok(list));
    settle();
    click(&by_id(&a.ui, "outlined")[0]);
    // One for the row, one for the wait of the tooltip.
    settle();
    settle();
    let tips = a.ui.global::<Tips>();
    assert!(tips.get_shown());
    a.trash
        .restored(Ok(("hardcore-1".into(), "Hardcore 1".into())));
    settle();
    assert!(!a.ui.global::<TrashState>().get_open());
    assert!(
        !tips.get_shown(),
        "«{}» stays without its row",
        tips.get_text()
    );
}

/// The second click of a double click on a bin of the trash lands on «Borrar para siempre»: it
/// does not answer a question that nobody has read. A later click does.
fn a_double_click_does_not_purge_an_instance() {
    let a = app("es");
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 720.0));
    let mut list = Vec::new();
    for i in 0..3 {
        let mut t = fixtures::trash::sample_trash()[0].clone();
        t.trash_id = format!("t{i}");
        list.push(t);
    }
    a.trash.open();
    a.trash.listed(Ok(list));
    settle();
    a.rec.take();
    let st = a.ui.global::<TrashState>();
    let bins: Vec<_> = by_id(&a.ui, "trash-purge").iter().map(edges).collect();
    st.invoke_ask_purge("t0".into());
    settle();
    let confirm = edges(
        &by_id(&a.ui, "confirm-purge")[0]
            .query_descendants()
            .match_accessible_label("Borrar para siempre")
            .find_first()
            .unwrap(),
    );
    st.invoke_cancel_confirm();
    settle();
    let point = bins
        .iter()
        .find_map(|b| shared_point(*b, confirm))
        .unwrap_or_else(|| panic!("no bin under {confirm:?}: {bins:?}"));
    double_click_at(&a.ui, point);
    let asked = a.rec.take();
    assert!(asked.is_empty(), "the second click deleted it: {asked:?}");
    assert!(st.get_confirm_open(), "the question is still there");
    click_at(&a.ui, point);
    settle();
    assert_eq!(a.rec.take().len(), 1, "a later click does delete it");
}

/// What the core says when the server of a loader cannot be reached.
fn loader_failure() -> Failure {
    Failure {
        kind: "network".into(),
        cause: Some("connect".into()),
        message: "Fabric no responde".into(),
        detail: "network: error sending request for url \
                 (https://meta.fabricmc.net/v2/versions/loader/1.21.5): client error (Connect): \
                 tcp connect error: Connection refused (os error 111)"
            .into(),
    }
}

/// The error of the loader versions, closed and with its details, ends above `below`.
fn loader_error_ends_above(ui: &MainWindow, below: &str) {
    let note = || by_label(ui, "Fabric no responde");
    let bottom = |e: &ElementHandle| e.absolute_position().y + e.size().height;
    let below = |state: &str| {
        let top = by_id(ui, below)
            .last()
            .unwrap_or_else(|| panic!("no «{below}»"))
            .absolute_position()
            .y;
        assert!(
            bottom(&note()) <= top,
            "{state}: the note ends at {} and «{below}» starts at {top}",
            bottom(&note()),
        );
    };
    below("closed");
    let (closed, details) = (note().size().height, by_label(ui, "Detalles"));
    click(&details);
    assert!(note().size().height > closed, "the details are open");
    below("open");
}

/// «Nueva instancia»: the error of the loader versions does not cover the buttons.
fn loader_error_leaves_the_buttons_of_new_instance() {
    let a = app("es");
    a.ctl.new_instance();
    a.create.versions_loaded(false, Ok(sample_versions(false)));
    let st = a.ui.global::<CreateInstanceState>();
    st.invoke_select_loader("fabric".into());
    a.create
        .loader_versions_loaded("fabric", "1.21.5", Err(loader_failure()));
    settle();
    loader_error_ends_above(&a.ui, "cancel");
}

/// «Cambiar versión»: the same, with the row of the backup, which comes before the buttons.
fn loader_error_leaves_the_backup_of_change_version() {
    let a = app("es");
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    a.change
        .open(shard_ui::change_version::Current::from_detail(
            &a.detail.detail().unwrap(),
        ));
    a.change.versions_loaded(false, Ok(sample_versions(false)));
    a.change
        .loader_versions_loaded("fabric", "1.21.4", Err(loader_failure()));
    settle();
    loader_error_ends_above(&a.ui, "backup");
}

/// «Close Shard?» goes above any dialog: when it is cancelled, the keyboard goes back to the one
/// that was open.
fn a_dialog_gets_the_keyboard_back_from_the_close_question() {
    let mut lost = vec![];
    let mut check = |a: &App, name: &str, open: &dyn Fn() -> bool| {
        settle();
        assert!(open(), "{name}");
        a.ui.set_close_dialog_open(true);
        settle();
        key(&a.ui, Key::Escape.into());
        settle();
        assert!(!a.ui.get_close_dialog_open() && open(), "{name}");
        key(&a.ui, Key::Escape.into());
        settle();
        if open() {
            lost.push(name.to_owned());
        }
    };
    let a = app("en");
    a.create.open();
    let st = a.ui.global::<CreateInstanceState>();
    check(&a, "New instance", &|| st.get_open());

    let a = app("en");
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    a.change
        .open(shard_ui::change_version::Current::from_detail(
            &a.detail.detail().unwrap(),
        ));
    let st = a.ui.global::<ChangeVersionState>();
    check(&a, "Change version", &|| st.get_open());

    let a = app("en");
    click(&by_id(&a.ui, "trash")[0]);
    let st = a.ui.global::<TrashState>();
    check(&a, "Trash", &|| st.get_open());

    let a = app("en");
    let st = a.ui.global::<AccountsState>();
    st.set_panel_open(true);
    check(&a, "Accounts", &|| st.get_panel_open());
    let st = a.ui.global::<InstanceState>();
    st.set_menu_open(true);
    check(&a, "the menu of an instance", &|| st.get_menu_open());
    assert!(lost.is_empty(), "Esc no longer closes: {lost:?}");
}

/// Without a connection both lists of «Cambiar versión» fail. In the smallest window the
/// dialog, with its title and its buttons, stays inside, also with the details open.
fn change_version_fits_when_both_lists_fail() {
    let mut out = Vec::new();
    let connect = "tcp connect error: Connection refused (os error 111)";
    let certificate = "invalid peer certificate: UnknownIssuer";
    for (lang, message, cause) in [
        ("es", "errNetConnect", connect),
        ("en", "errNetConnect", connect),
        ("es", "errNetTlsCert", certificate),
        ("en", "errNetTlsCert", certificate),
    ] {
        let a = app(lang);
        a.ui.window().set_size(slint::PhysicalSize::new(960, 600));
        a.ctl.appearance.resized(960.0, 600.0);
        let id = "survival-amigos";
        a.detail.open(id, Some(InstanceTab::Settings));
        a.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        a.change
            .open(shard_ui::change_version::Current::from_detail(
                &a.detail.detail().unwrap(),
            ));
        let no_connection = |url: &str| Failure {
            kind: "network".into(),
            cause: Some("connect".into()),
            message: shard_ui::i18n::text(lang, message),
            detail: format!(
                "network/connect: error sending request for url ({url}): client error (Connect): \
                 {cause}"
            ),
        };
        let versions = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
        a.change
            .versions_loaded(false, Err(no_connection(versions)));
        let builds = "https://meta.fabricmc.net/v2/versions/loader/1.21.4";
        a.change
            .loader_versions_loaded("fabric", "1.21.4", Err(no_connection(builds)));
        settle();
        let height = a.ui.window().size().height as f32 / a.ui.window().scale_factor();
        let mut look = |state: &str| {
            let [_, top, _, bottom] = edges(&by_id(&a.ui, "dialog")[0]);
            if top < 0.0 || bottom > height {
                out.push(format!(
                    "{lang}, {message}, {state}: from {top} to {bottom} in a window of {height}"
                ));
            }
        };
        look("closed");
        let label = shard_ui::i18n::text(lang, "details");
        let details = || {
            let mut found = all_by_label(&a.ui, &label);
            found.retain(|e| e.accessible_role() == Some(AccessibleRole::Button));
            found
        };
        let notes = details().len();
        assert!(notes > 0, "no error is shown");
        for i in 0..notes {
            // What is out of the window cannot be pressed.
            if let Some(toggle) = details().get(i) {
                click(toggle);
            }
        }
        look("with the details open");
    }
    assert!(out.is_empty(), "out of the window: {out:#?}");
}

/// Another instance takes the id of a deleted one, also when that one was still being prepared to
/// play: it was never opened, so it is idle and the answer of the old launch is not for it.
fn an_instance_created_again_does_not_inherit_a_launch() {
    use lcore::events::Event;
    use shard_ui::instances::Phase;
    let a = app("en");
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.ctl.play(id);
    let holder = || a.ctl.model.borrow().launches.holder(id);
    let old = holder();
    let progress = Event::Progress {
        task_id: 7,
        owner: Some(id.into()),
        stage: "assets".into(),
        done: 1,
        total: 2,
        unit: lcore::events::ProgressUnit::Files,
    };
    a.ctl.on_event(&progress);
    assert!(matches!(
        a.ctl.model.borrow().phase(id),
        Phase::Downloading { .. }
    ));

    a.detail.deleted(id, "Survival", Ok(()));
    // Created again with the same name: it has the same id.
    a.ctl.set_instances(fixtures::sample_instances());
    settle();
    let fresh = a.ctl.model.borrow().phase(id);

    // The old launch ends.
    let gone = lcore::Error::InstanceNotFound(id.into());
    let gone = || Err(shard_ui::launch::Failure::from_error(&gone));
    a.ctl.launch_answered(id, old, gone());
    settle();
    let late = a.ctl.model.borrow().phase(id);
    assert_eq!(
        (fresh, late, a.ctl.launch_failure(id).present),
        (Phase::Idle, Phase::Idle, false),
        "(once created again, after the old launch ends, its failure) of an instance never opened"
    );
    assert!(!a.ui.get_toast_error(), "«{}»", toast(&a.ui));

    // Play in the new one before the old launch ends: each answer is for its own.
    a.ctl.play(id);
    a.ctl.on_event(&progress);
    a.ctl.launch_answered(id, old, gone());
    assert_eq!(a.ctl.model.borrow().phase(id), Phase::Preparing);
    a.ctl.launch_answered(id, holder(), gone());
    assert_eq!(a.ctl.model.borrow().phase(id), Phase::Error);
}

/// The same when the CLI or an agent deletes it: the app only reads the list again. One that
/// comes back from the trash is the same one, and its launch goes on.
fn an_instance_replaced_from_outside_does_not_inherit_a_launch() {
    use shard_ui::instances::Phase;
    let a = app("en");
    let id = "survival-amigos";
    let holder = || a.ctl.model.borrow().launches.holder(id);
    let phase = || a.ctl.model.borrow().phase(id);
    a.ctl.play(id);
    let old = holder();
    let mut list = fixtures::sample_instances();
    list.retain(|r| r.id != id);
    a.ctl.set_instances(list);
    a.ctl.set_instances(fixtures::sample_instances());
    assert_eq!((phase(), holder()), (Phase::Preparing, old), "recovered");

    let mut list = fixtures::sample_instances();
    list.iter_mut().find(|r| r.id == id).unwrap().created_at += 60;
    a.ctl.set_instances(list.clone());
    let fresh = phase();
    let gone = lcore::Error::InstanceNotFound(id.into());
    let gone = shard_ui::launch::Failure::from_error(&gone);
    a.ctl.launch_answered(id, old, Err(gone));
    assert_eq!(
        (fresh, phase()),
        (Phase::Idle, Phase::Idle),
        "created again"
    );

    // Its own launch is not touched by reading the same list again.
    a.ctl.play(id);
    a.ctl.set_instances(list);
    assert_eq!(phase(), Phase::Preparing);
}

#[test]
fn dialogos_de_instancias() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    crear_elige_version_loader_y_nombre();
    la_version_del_loader_vuelve_a_la_mas_reciente();
    crear_valida_el_nombre_snapshots_y_cancelar();
    crear_descarta_respuestas_de_un_dialogo_cerrado();
    cambiar_version_avisa_solo_si_aplica();
    cambiar_version_con_y_sin_copia();
    going_up_with_mods_offers_the_other_way();
    upgrade_with_everything_ready();
    upgrade_with_missing_mods_says_what_it_leaves_off();
    upgrade_recommends_what_a_late_pack_does_have();
    upgrade_cancels_and_tells_what_happened();
    upgrade_shows_another_plan_if_the_instance_changed();
    upgrade_fits_in_the_smallest_window();
    a_loader_without_versions_is_not_created_nor_changed_to();
    actualizar_loader_desde_el_menu();
    papelera_recuperar_borrar_y_vaciar();
    a_failed_restore_reads_the_trash_again();
    papelera_de_las_tres_ediciones();
    loader_error_leaves_the_buttons_of_new_instance();
    loader_error_leaves_the_backup_of_change_version();
    the_tooltip_goes_away_with_its_dialog();
    the_tooltip_of_a_row_goes_away_with_the_trash();
    a_double_click_does_not_purge_an_instance();
    a_dialog_gets_the_keyboard_back_from_the_close_question();
    change_version_fits_when_both_lists_fail();
    an_instance_created_again_does_not_inherit_a_launch();
    an_instance_replaced_from_outside_does_not_inherit_a_launch();
}
