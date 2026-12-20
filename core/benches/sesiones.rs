//! Game records of all instances (`.last_launch.json`): the UI poll
//! (`external_running_instances`, every 3 s forever) and the reconciliation
//! (`reconcile_sessions`, at startup; `reconcile_instances`, at launch and in the poll).
//! With 17, 200 and 1000 instances in a tempdir, no network.
//! Two out of three have the record closed and the rest have none; only the poll also
//! carries two open ones of a process that is not the game.

mod comun;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::Core;

/// Writes the record of `id` by hand (the core does not expose it outside the crate).
fn registro(core: &Core, id: &str, running: bool) {
    let json = format!(
        r#"{{"started_at":1700000000,"pid":{},"running":{running},"ended_at":{}}}"#,
        std::process::id(),
        if running { "null" } else { "1700000600" }
    );
    std::fs::write(
        core.instance_dir(id).unwrap().join(".last_launch.json"),
        json,
    )
    .unwrap();
}

fn sesiones(c: &mut Criterion) {
    let rt = comun::runtime();
    let mut group = c.benchmark_group("sesiones");
    for n in [17usize, 200, 1000] {
        let dir = tempfile::tempdir().unwrap();
        let core = rt.block_on(comun::core_en(dir.path(), true));
        let ids = rt.block_on(comun::crear_instancias(&core, n));
        for (i, id) in ids.iter().enumerate() {
            if i % 3 != 0 {
                registro(&core, id, false);
            }
        }
        let una = [ids[n / 2].clone()];

        group.bench_with_input(BenchmarkId::new("reconcile", n), &n, |b, _| {
            b.iter(|| assert_eq!(rt.block_on(core.reconcile_sessions()).unwrap(), 0));
        });
        group.bench_with_input(BenchmarkId::new("reconcile_una", n), &n, |b, _| {
            b.iter(|| assert_eq!(rt.block_on(core.reconcile_instances(&una)).unwrap(), 0));
        });
        // Open ones with this process's pid: alive for the system, but it is not the instance's
        // game, so the poll discards it after looking at it.
        for id in ids.iter().take(2) {
            registro(&core, id, true);
        }
        group.bench_with_input(BenchmarkId::new("external_running", n), &n, |b, _| {
            b.iter(|| {
                assert!(
                    rt.block_on(core.external_running_instances())
                        .unwrap()
                        .is_empty()
                )
            });
        });
    }
    group.finish();
}

criterion_group!(benches, sesiones);
criterion_main!(benches);
