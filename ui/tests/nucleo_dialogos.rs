//! Instance dialogs against the real core (`lcore` in a temporary folder, no network):
//! create a vanilla instance, change its version with a previous backup, send it to the
//! trash, recover it and delete it for good. Real clicks on the UI, the work in tokio
//! (`CoreCreate`, `CoreChangeVersion`, `CoreTrash`) and the results coming back through
//! `invoke_from_event_loop`. It checks what is left on disk.
//!
//! Without network there is no version manifest: the test checks that the dialog says so and
//! delivers a list (as if it had arrived) to continue.
//!
//! A single `#[test]` (Slint's test backend starts once per process), with threads and
//! real time so the event loop runs.

mod comun;
use comun::*;

use std::sync::Arc;

use i_slint_backend_testing::ElementHandle;
use lcore::{Core, Options};
use shard_ui::backend::{self, Backend};
use shard_ui::change_version::{ChangeVersion, CoreChangeVersion};
use shard_ui::controller::Controller;
use shard_ui::create_instance::{CoreCreate, CreateInstance, Version};
use shard_ui::instance::{CoreInstance, InstanceDetail};
use shard_ui::trash::{CoreTrash, Trash};
use shard_ui::{
    ChangeVersionState, CreateInstanceState, InstanceState, MainWindow, Route, TrashState,
};
use slint::platform::PointerEventButton;
use slint::{ComponentHandle, Model};

/// Like `comun::wait`, but with a 20 s limit.
fn wait(what: &str, cond: impl Fn() -> bool + 'static) {
    comun::wait_hasta(what, 20, cond);
}

fn click_label(ui: &MainWindow, label: &str) {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay «{label}»"))
        .mock_single_click(PointerEventButton::Left);
}

fn click_id(ui: &MainWindow, id: &str, n: usize) {
    by_id(ui, id)[n].mock_single_click(PointerEventButton::Left);
}

/// The app with one instance, «Suelta», that the CLI deletes while the app is open.
struct Outside {
    ui: MainWindow,
    ctl: std::rc::Rc<Controller>,
    detail: std::rc::Rc<InstanceDetail>,
    id: String,
    core: Core,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl Outside {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let core = rt
            .block_on(Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                offline: true,
                secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            }))
            .unwrap();
        let new = lcore::instance::NewInstance {
            name: "Suelta".into(),
            game: comun::game(lcore::instance::LoaderKind::Vanilla, "1.21.4", None),
        };
        let id = rt.block_on(core.create_instance(new)).unwrap().id;
        let b = Backend::new(core.clone(), rt.handle().clone());
        let ui = MainWindow::new().unwrap();
        ui.set_animate_background(false);
        let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
        backend::install(ctl.clone());
        let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(b.clone())));
        b.load();
        let (c, i) = (ctl.clone(), id.clone());
        wait("the instance", move || c.instance_item(&i).is_some());
        ui.show().unwrap();
        Self {
            ui,
            ctl,
            detail,
            id,
            core,
            rt,
            _dir: dir,
        }
    }

    fn delete_outside(&self) {
        self.rt
            .block_on(self.core.delete_instance(&self.id))
            .unwrap();
    }
}

/// «Eliminar instancia» on one that is already gone: it leaves the list, it does not stay as a
/// card that nothing can remove, and another one with its name starts without its error.
fn deleting_an_instance_that_is_gone_takes_it_off_the_list() {
    let a = Outside::new();
    a.detail.open(&a.id, None);
    let d = a.detail.clone();
    wait("the detail", move || d.detail().is_some());
    let failure = shard_ui::launch::Failure::Launch {
        kind: "network".into(),
        cause: None,
        message: String::new(),
    };
    a.ctl.launch_done(&a.id, Err(failure));
    a.ui.set_toast_message("".into());
    a.delete_outside();
    a.ui.global::<InstanceState>().invoke_delete();
    let w = a.ui.as_weak();
    wait("an answer", move || {
        !w.unwrap().get_toast_message().is_empty()
    });
    let (c, id) = (a.ctl.clone(), a.id.clone());
    comun::wait_hasta("the list without the deleted instance", 5, move || {
        c.instance_item(&id).is_none()
    });
    let (c, id) = (a.ctl.clone(), a.id.clone());
    comun::wait_hasta("its id without the old error", 5, move || {
        c.model.borrow().phase(&id) == shard_ui::instances::Phase::Idle
    });
}

/// Opening one that is already gone says «Esta instancia ya no existe», not a page without data,
/// and another one with its name starts without its error.
fn opening_an_instance_that_is_gone_says_so() {
    let a = Outside::new();
    let failure = shard_ui::launch::Failure::Launch {
        kind: "network".into(),
        cause: None,
        message: String::new(),
    };
    a.ctl.launch_done(&a.id, Err(failure));
    a.delete_outside();
    a.detail.open(&a.id, None);
    let w = a.ui.as_weak();
    comun::wait_hasta("the notice that it no longer exists", 5, move || {
        let ui = w.unwrap();
        let st = ui.global::<InstanceState>();
        st.get_id().is_empty() || !st.get_found()
    });
    let (c, id) = (a.ctl.clone(), a.id.clone());
    comun::wait_hasta("its id without the old error", 5, move || {
        c.model.borrow().phase(&id) == shard_ui::instances::Phase::Idle
    });
}

#[test]
fn dialogos_con_el_nucleo_real() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let b = Backend::new(core.clone(), rt.handle().clone());

    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let ctl = Controller::new(&ui, "es", Box::new(now), Box::new(NoActions));
    backend::install(ctl.clone());
    ctl.set_instances(vec![]);
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(b.clone())));
    let create = CreateInstance::new(&ui, ctl.clone(), Box::new(CoreCreate::new(b.clone())));
    let trash = Trash::new(
        &ui,
        ctl.clone(),
        Box::new(CoreTrash(b.clone())),
        Box::new(now),
    );
    shard_ui::create_instance::dialog_hooks(&ctl, &create, &trash);
    let _change = ChangeVersion::new(&ui, detail.clone(), Box::new(CoreChangeVersion(b.clone())));
    ui.set_route(Route::Instances);
    ui.show().unwrap();

    // --- Create ---------------------------------------------------------------
    // Without network the manifest does not arrive: the dialog says so and blocks creating.
    ctl.new_instance();
    let w = ui.as_weak();
    wait("error de versiones", move || {
        !w.unwrap()
            .global::<CreateInstanceState>()
            .get_picker()
            .error
            .is_empty()
    });
    assert!(!ui.global::<CreateInstanceState>().get_can_create());
    // With a list (as if it had arrived), vanilla 1.21.5.
    create.versions_loaded(
        false,
        Ok(vec![
            Version::new("1.21.5", "release"),
            Version::new("1.21.4", "release"),
        ]),
    );
    // «Nueva instancia» starts with the edition.
    click_label(&ui, "Java");
    let w = ui.as_weak();
    wait("versión elegida", move || {
        w.unwrap().global::<CreateInstanceState>().get_can_create()
    });
    assert_eq!(
        ui.global::<CreateInstanceState>().get_name(),
        "Minecraft 1.21.5"
    );
    click_label(&ui, "Crear");
    let w = ui.as_weak();
    wait("instancia creada", move || {
        w.unwrap().get_toast_message() == "Instancia «Minecraft 1.21.5» creada"
    });
    assert!(!ui.global::<CreateInstanceState>().get_open());
    let list = rt.block_on(core.list_instances()).unwrap();
    assert_eq!(list.len(), 1);
    let id = list[0].id.clone();
    assert_eq!(
        (list[0].game.mc.as_str(), list[0].game.loader.as_str()),
        ("1.21.5", "vanilla")
    );
    assert!(
        core.instance_game_dir(&id).unwrap().is_dir(),
        "carpeta del juego creada"
    );
    assert_eq!(
        detail.id().as_deref(),
        Some(id.as_str()),
        "se abre la nueva"
    );
    assert_eq!(ctl.model.borrow().all.len(), 1, "la lista se recargó");

    // --- Change version (with a previous backup) ------------------------------
    let d = detail.clone();
    wait("detalle cargado", move || d.detail().is_some());
    opening_change_version_shows_what_is_on_disk(&ui, &detail, &core, &rt, &id);
    click_label(&ui, "Más opciones");
    let w = ui.as_weak();
    wait("menú", move || !by_id(&w.unwrap(), "menu").is_empty());
    click_label(&ui, "Cambiar versión");
    let w = ui.as_weak();
    wait("diálogo de versión", move || {
        w.unwrap().global::<ChangeVersionState>().get_open()
    });
    let w = ui.as_weak();
    wait("error de versiones", move || {
        !w.unwrap()
            .global::<ChangeVersionState>()
            .get_picker()
            .error
            .is_empty()
    });
    shard_ui::change_version::with(|c| {
        c.versions_loaded(
            false,
            Ok(vec![
                Version::new("1.21.5", "release"),
                Version::new("1.21.4", "release"),
            ]),
        )
    });
    click_label(&ui, "1.21.4");
    let w = ui.as_weak();
    wait("se puede aplicar", move || {
        w.unwrap().global::<ChangeVersionState>().get_can_apply()
    });
    click_label(&ui, "Cambiar versión");
    let w = ui.as_weak();
    wait("versión cambiada", move || {
        w.unwrap().get_toast_message() == "Versión cambiada a 1.21.4 · Vanilla"
    });
    let i = rt.block_on(core.get_instance(&id)).unwrap();
    assert_eq!(i.game.mc, "1.21.4");
    let backups = rt.block_on(core.list_backups(&id)).unwrap();
    assert_eq!(backups.len(), 1, "copia antes de cambiar");
    assert_eq!(
        backups[0].label.as_deref(),
        Some("Antes de cambiar desde 1.21.5 · Vanilla")
    );

    // --- Papelera: recuperar ------------------------------------------------
    rt.block_on(core.delete_instance(&id)).unwrap();
    ctl.show_trash();
    let w = ui.as_weak();
    wait("papelera con una", move || {
        w.unwrap().global::<TrashState>().get_items().row_count() == 1
    });
    let item = ui.global::<TrashState>().get_items().row_data(0).unwrap();
    assert_eq!(
        (item.name.as_str(), item.days_left),
        ("Minecraft 1.21.5", 30)
    );
    click_id(&ui, "outlined", 0);
    let w = ui.as_weak();
    wait("recuperada", move || {
        w.unwrap().get_toast_message() == "«Minecraft 1.21.5» se recuperó"
    });
    assert!(!ui.global::<TrashState>().get_open());
    assert_eq!(rt.block_on(core.list_instances()).unwrap().len(), 1);
    assert!(rt.block_on(core.list_trash()).unwrap().is_empty());
    assert_eq!(
        rt.block_on(core.list_backups(&id)).unwrap().len(),
        1,
        "la copia vuelve con ella"
    );

    // --- Trash: delete for good -----------------------------------------------
    rt.block_on(core.delete_instance(&id)).unwrap();
    ctl.show_trash();
    let w = ui.as_weak();
    wait("papelera con una", move || {
        w.unwrap().global::<TrashState>().get_items().row_count() == 1
    });
    click_id(&ui, "trash-purge", 0);
    let w = ui.as_weak();
    wait("confirmación", move || {
        w.unwrap().global::<TrashState>().get_confirm_open()
    });
    by_id(&ui, "confirm-purge")[0]
        .query_descendants()
        .match_accessible_label("Borrar para siempre")
        .find_first()
        .unwrap()
        .mock_single_click(PointerEventButton::Left);
    let w = ui.as_weak();
    wait("papelera vacía", move || {
        w.unwrap().global::<TrashState>().get_state() == 1
    });
    assert!(rt.block_on(core.list_trash()).unwrap().is_empty());
    assert_eq!(
        std::fs::read_dir(core.paths().trash_dir()).unwrap().count(),
        0,
        "nada en trash/"
    );
    assert!(rt.block_on(core.list_instances()).unwrap().is_empty());
    deleting_an_instance_that_is_gone_takes_it_off_the_list();
    opening_an_instance_that_is_gone_says_so();
}

/// The CLI changes the version with the instance open: «Cambiar versión» starts from what is on
/// disk, so that applying another change does not bring the old one back.
fn opening_change_version_shows_what_is_on_disk(
    ui: &MainWindow,
    detail: &InstanceDetail,
    core: &Core,
    rt: &tokio::runtime::Runtime,
    id: &str,
) {
    let st = ui.global::<ChangeVersionState>();
    let set_mc = |mc: &str| {
        rt.block_on(core.update_instance(id, |i| i.game.mc = mc.into()))
            .unwrap();
    };
    set_mc("1.21.4");
    ui.global::<InstanceState>().invoke_change_version();
    assert!(st.get_open());
    let w = ui.as_weak();
    wait("the version on disk", move || {
        let ui = w.unwrap();
        let st = ui.global::<ChangeVersionState>();
        st.get_current() == "1.21.4 · Vanilla" && !st.get_changed()
    });
    st.invoke_cancel();

    set_mc("1.21.5");
    detail.reload();
}
