//! Detección de Java: sondear un ejecutable (lanza un proceso) y buscar la
//! Java gestionada de una versión mayor. Con ejecutables falsos en un
//! tempdir; sin Java real ni red. Solo en Unix (los falsos son scripts).

mod comun;

use criterion::{Criterion, criterion_group, criterion_main};

fn java(c: &mut Criterion) {
    let rt = comun::runtime();
    let dir = tempfile::tempdir().unwrap();
    let core = rt.block_on(comun::core_en(dir.path(), true));
    let gestionada = core.paths().java_dir().join("21").join("bin").join("java");
    if comun::java_falsa(&gestionada, "21.0.2").is_none() {
        eprintln!("java: sin ejecutables falsos en esta plataforma; se omite");
        return;
    }

    let mut group = c.benchmark_group("java");
    group.bench_function("probe", |b| {
        b.iter(|| {
            let java = rt.block_on(lcore::java::probe(&gestionada)).unwrap();
            assert_eq!(java.major, 21);
            java
        });
    });
    // Acierta en la Java gestionada y no mira el sistema.
    group.bench_function("find_java_gestionada", |b| {
        b.iter(|| {
            let java = rt.block_on(core.find_java(21)).unwrap().expect("Java 21");
            assert_eq!(java.major, 21);
            java
        });
    });
    group.finish();
}

criterion_group!(benches, java);
criterion_main!(benches);
