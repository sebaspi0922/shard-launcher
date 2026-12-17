//! Con dos lanzamientos a la vez, cada progreso se pinta en la tarjeta de su
//! instancia, sea cual sea el orden en que lleguen las tareas.
//!
//! Un solo `#[test]`: el backend de pruebas de Slint se inicia una vez por
//! proceso.

mod comun;
use comun::NoActions;

use lcore::events::{Event, ProgressUnit};
use shard_ui::controller::Controller;
use shard_ui::{InstancesState, LaunchPhase, MainWindow};
use slint::{ComponentHandle, Model};

fn progreso(task_id: u64, owner: &str, stage: &str, done: u64, total: u64) -> Event {
    Event::Progress {
        task_id,
        owner: Some(owner.into()),
        stage: stage.into(),
        done,
        total,
        unit: ProgressUnit::Files,
    }
}

/// Fase y avance que pinta la tarjeta de `id` en Instancias.
fn tarjeta(ui: &MainWindow, id: &str) -> (LaunchPhase, u64, u64) {
    let items = ui.global::<InstancesState>().get_items();
    let it = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .find(|it| it.id == id)
        .expect("la tarjeta existe");
    (
        it.launch.phase,
        it.launch.done as u64,
        it.launch.total as u64,
    )
}

#[test]
fn dos_lanzamientos_a_la_vez_pintan_cada_progreso_en_su_tarjeta() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let ctl = Controller::new(
        &ui,
        "es",
        Box::new(|| shard_ui::fixtures::NOW),
        Box::new(NoActions),
    );
    ctl.set_instances(shard_ui::fixtures::sample_instances());
    let (a, b) = ("survival-amigos", "vanilla-puro");
    ctl.play(a);
    ctl.play(b);

    // La tarea de `b` (la 2) avisa antes que la de `a` (la 1).
    ctl.on_event(&progreso(2, b, "libraries", 5, 10));
    assert_eq!(
        tarjeta(&ui, b),
        (LaunchPhase::Downloading, 5, 10),
        "el progreso de b se pinta en b"
    );
    assert_eq!(
        tarjeta(&ui, a),
        (LaunchPhase::Preparing, 0, 0),
        "a todavía no descarga"
    );

    ctl.on_event(&progreso(1, a, "assets", 3, 40));
    assert_eq!(tarjeta(&ui, a), (LaunchPhase::Downloading, 3, 40));
    assert_eq!(tarjeta(&ui, b), (LaunchPhase::Downloading, 5, 10));

    // Al acabar la de `b`, solo `b` vuelve a «Preparando».
    ctl.on_event(&Event::TaskFinished {
        task_id: 2,
        ok: true,
        message: None,
    });
    assert_eq!(tarjeta(&ui, b), (LaunchPhase::Preparing, 0, 0));
    assert_eq!(tarjeta(&ui, a), (LaunchPhase::Downloading, 3, 40));
}
