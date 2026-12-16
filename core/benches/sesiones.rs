//! Registros de partida de todas las instancias (`.last_launch.json`): el sondeo
//! de la UI (`external_running_instances`, cada 3 s para siempre) y la
//! reconciliación (`reconcile_sessions`, al arrancar; `reconcile_instances`, al
//! lanzar y en el sondeo). Con 17, 200 y 1000 instancias en un tempdir, sin red.
//! Dos de cada tres tienen el registro cerrado y el resto no lo tiene; solo el
//! sondeo lleva además dos abiertos de un proceso que no es el juego.

mod comun;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::Core;

/// Escribe el registro de `id` a mano (el núcleo no lo expone fuera del crate).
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
        // Abiertos con el pid de este proceso: vivo para el sistema, pero no es el
        // juego de la instancia, así que el sondeo lo descarta tras mirarlo.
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
