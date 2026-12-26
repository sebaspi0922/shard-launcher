//! What is left of an instance after it is deleted, against the real core.

mod comun;

/// Deleting an instance forgets its crash and its console: another one created with the same
/// name gets the same id, and it has never been opened.
#[test]
fn an_instance_created_again_starts_clean() {
    use comun::*;
    use lcore::events::Event;
    use lcore::instance::{LoaderKind, NewInstance};
    use shard_ui::backend::{self, Backend};
    use shard_ui::console::{Console, RawLine};
    use shard_ui::controller::Controller;
    use shard_ui::instance::{CoreInstance, InstanceDetail};
    use shard_ui::instances::Phase;
    use shard_ui::{InstanceState, InstanceTab, MainWindow, Notices};
    use slint::ComponentHandle;

    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let core = rt
        .block_on(lcore::Core::open(lcore::Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            ..Default::default()
        }))
        .unwrap();
    let new = NewInstance {
        name: "Survival".into(),
        game: game(LoaderKind::Vanilla, "1.21.5", None),
    };
    let id = rt.block_on(core.create_instance(new.clone())).unwrap().id;
    let b = Backend::new(core.clone(), rt.handle().clone());
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(&ui, "es", Box::new(|| 0), Box::new(NoActions));
    backend::install(ctl.clone());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(CoreInstance(b.clone())));
    let console = Console::new(&ui, &detail);
    ui.show().unwrap();
    b.load();
    let (c, i) = (ctl.clone(), id.clone());
    wait("the list", move || c.model.borrow().by_id(&i).is_some());

    // Its game ends badly.
    detail.open(&id, Some(InstanceTab::Logs));
    ctl.on_event(&Event::GameStarted {
        game_id: 7,
        instance_id: id.clone(),
        pid: None,
    });
    console.started(7, &id);
    console.lines(7, vec![RawLine::new("the old game", false)]);
    ctl.on_event(&Event::GameExited {
        game_id: 7,
        instance_id: id.clone(),
        code: Some(1),
        seconds_played: 5,
    });
    assert_eq!(ctl.model.borrow().phase(&id), Phase::Error);

    // Deleted from its page, and created again.
    ui.global::<InstanceState>().invoke_delete();
    let (c, d) = (ctl.clone(), detail.clone());
    wait("deleted", move || {
        c.model.borrow().all.is_empty() && d.id().is_none()
    });
    let again = rt.block_on(core.create_instance(new)).unwrap();
    assert_eq!(again.id, id, "a deleted id is free");
    b.load();
    let (c, i) = (ctl.clone(), id.clone());
    wait("the new one", move || c.model.borrow().by_id(&i).is_some());

    let phase = ctl.model.borrow().phase(&id);
    let failure = ctl.launch_failure(&id).title.to_string();
    let lines = console.buffer(&id).map_or(0, |b| b.len());
    let notice = ui.global::<Notices>().get_crash_shown();
    assert_eq!(
        (phase, failure.as_str(), lines, notice),
        (Phase::Idle, "", 0, false),
        "(phase, failure, console lines, crash notice) of an instance never opened"
    );

    replaced_from_outside(&rt, &core, &b, &ctl, &console, &id);
}

/// Deleted and created again by a command or an agent, with Shard open: the console does not have
/// the lines of the previous one either.
fn replaced_from_outside(
    rt: &tokio::runtime::Runtime,
    core: &lcore::Core,
    b: &shard_ui::backend::Backend,
    ctl: &std::rc::Rc<shard_ui::controller::Controller>,
    console: &shard_ui::console::Console,
    id: &str,
) {
    use lcore::events::Event;
    use lcore::instance::{LoaderKind, NewInstance};
    use shard_ui::console::RawLine;

    ctl.on_event(&Event::GameStarted {
        game_id: 8,
        instance_id: id.to_owned(),
        pid: None,
    });
    console.started(8, id);
    console.lines(8, vec![RawLine::new("the old game", false)]);
    ctl.on_event(&Event::GameExited {
        game_id: 8,
        instance_id: id.to_owned(),
        code: Some(0),
        seconds_played: 5,
    });
    assert_eq!(console.buffer(id).map_or(0, |b| b.len()), 1);

    let before = rt.block_on(core.get_instance(id)).unwrap().created_at;
    rt.block_on(core.delete_instance(id)).unwrap();
    // The date of creation, in seconds, is what tells one from the other.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let again = rt.block_on(core.create_instance(NewInstance {
        name: "Survival".into(),
        game: comun::game(LoaderKind::Vanilla, "1.21.5", None),
    }));
    let again = again.unwrap();
    assert_eq!(again.id, id);
    assert_ne!(again.created_at, before);
    b.load();
    let (c, i) = (ctl.clone(), id.to_owned());
    comun::wait("the replacement", move || {
        c.model.borrow().by_id(&i).map(|r| r.created_at) == Some(again.created_at)
    });
    assert_eq!(
        console.buffer(id).map_or(0, |b| b.len()),
        0,
        "console lines of an instance never opened"
    );
}
