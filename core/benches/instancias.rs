//! List and read of instances (Home and Instances in the UI, `shard instance list`).
//! With 17 (the typical case), 200 and 1000 instances in a tempdir, no network.

mod comun;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};

fn instancias(c: &mut Criterion) {
    let rt = comun::runtime();
    let mut group = c.benchmark_group("instancias");
    for n in [17usize, 200, 1000] {
        let dir = tempfile::tempdir().unwrap();
        let core = rt.block_on(comun::core_en(dir.path(), true));
        let ids = rt.block_on(comun::crear_instancias(&core, n));
        let medio = ids[n / 2].clone();

        group.bench_with_input(BenchmarkId::new("list_instances", n), &n, |b, _| {
            b.iter(|| {
                let lista = rt.block_on(core.list_instances()).unwrap();
                assert_eq!(lista.len(), n);
                lista
            });
        });
        group.bench_with_input(BenchmarkId::new("get_instance", n), &n, |b, _| {
            b.iter(|| rt.block_on(core.get_instance(&medio)).unwrap());
        });
    }
    group.finish();
}

criterion_group!(benches, instancias);
criterion_main!(benches);
