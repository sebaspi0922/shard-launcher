//! Java detection: probing an executable (it launches a process) and looking for the Java
//! of a major version, as every launch does. With fake executables in a tempdir (Unix
//! only: they are scripts) and, if there is a Java in the `PATH`, also with the real one,
//! which is what the user notices: starting a whole JVM costs much more than a `sh`.
//! No network.

mod comun;

use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};

/// Sets the modification date of `path` to one hour ago.
fn antiguo(path: &std::path::Path) {
    let hace_una_hora = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(hace_una_hora))
        .expect("envejecer el ejecutable falso");
}

/// First executable `java` in the `PATH`, if any.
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

    // A JDK installed long ago, not just created by the bench; with its `release`, without
    // which the probe cache does not trust a Java.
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
    // It hits the managed Java and does not look at the system.
    group.bench_function("find_java_gestionada", |b| {
        b.iter(|| {
            let java = rt.block_on(core.find_java(21)).unwrap().expect("Java 21");
            assert_eq!(java.major, 21);
            java
        });
    });
    group.finish();
}

/// With the system's real Java: what the probe of each launch really costs.
/// `find_java(17)` finds no managed one and falls back to the system ones, like a user
/// with no Java downloaded by Shard.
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
