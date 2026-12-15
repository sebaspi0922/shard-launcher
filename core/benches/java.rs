//! Detección de Java: sondear un ejecutable (lanza un proceso) y buscar la
//! Java de una versión mayor, como hace cada lanzamiento. Con ejecutables
//! falsos en un tempdir (solo Unix: son scripts) y, si hay una Java en el
//! `PATH`, también con la real, que es lo que nota el usuario: arrancar una
//! JVM entera cuesta mucho más que un `sh`. Sin red.

mod comun;

use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};

/// Pone la fecha de modificación de `path` una hora atrás.
fn antiguo(path: &std::path::Path) {
    let hace_una_hora = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(hace_una_hora))
        .expect("envejecer el ejecutable falso");
}

/// Primera `java` ejecutable del `PATH`, si hay.
fn java_del_sistema() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "java.exe" } else { "java" };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
}

fn java(c: &mut Criterion) {
    let rt = comun::runtime();
    let dir = tempfile::tempdir().unwrap();
    let core = rt.block_on(comun::core_en(dir.path(), true));
    let gestionada = core.paths().java_dir().join("21").join("bin").join("java");
    if comun::java_falsa(&gestionada, "21.0.2").is_none() {
        eprintln!("java: sin ejecutables falsos en esta plataforma; se omite");
        return;
    }

    // Un JDK instalado hace tiempo, no recién creado por el bench; con su
    // `release`, sin el cual la caché del sondeo no se fía de una Java.
    let release = gestionada
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("release");
    std::fs::write(&release, "JAVA_VERSION=\"21.0.2\"\n").expect("release falso");
    antiguo(&gestionada);
    antiguo(&release);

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

/// Con la Java real del sistema: lo que cuesta de verdad el sondeo de cada
/// lanzamiento. `find_java(17)` no encuentra gestionada y cae a las del
/// sistema, como un usuario sin Java descargada por Shard.
fn java_real(c: &mut Criterion) {
    let Some(bin) = java_del_sistema() else {
        eprintln!("java_real: no hay Java en el PATH; se omite");
        return;
    };
    let rt = comun::runtime();
    let dir = tempfile::tempdir().unwrap();
    let core = rt.block_on(comun::core_en(dir.path(), true));
    let mut group = c.benchmark_group("java_real");
    group.sample_size(20);
    group.bench_function("probe", |b| {
        b.iter(|| rt.block_on(lcore::java::probe(&bin)).unwrap());
    });
    group.bench_function("find_java_sistema", |b| {
        b.iter(|| rt.block_on(core.find_java(17)).unwrap());
    });
    group.finish();
}

criterion_group!(benches, java, java_real);
criterion_main!(benches);
