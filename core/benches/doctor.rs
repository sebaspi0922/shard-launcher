//! Doctor: `diagnose` on a Fabric instance with many mods, no network.
//!
//! The jars are generated in a tempdir: some loose ones (`fabric.mod.json` and a few
//! hundred classes) and others with 40 nested jars of ~50 KB, like fabric-api. One is
//! broken, so the error path is measured too.
//! Before measuring, one diagnosis is run to fill the hash cache: what is measured is the
//! diagnosis the user repeats.

mod comun;

use std::fs::File;
use std::io::Write;
use std::path::Path;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

/// Clases por mod suelto.
const CLASES: usize = 300;
/// Nested jars of the "big" mods (like fabric-api).
const ANIDADOS: usize = 40;
/// One mod in every so many carries nested jars.
const CADA: usize = 10;

/// Deterministic bytes (xorshift) with a repeated chunk, so deflate works as with real
/// classes: it is neither empty nor incompressible.
fn bytes(semilla: u64, n: usize) -> Vec<u8> {
    let mut x = semilla.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let b = x.to_le_bytes();
        out.extend_from_slice(&b[..4]);
        out.extend_from_slice(&b[..4]);
    }
    out.truncate(n);
    out
}

fn manifiesto(id: &str, anidados: &[String]) -> String {
    let jars: Vec<String> = anidados
        .iter()
        .map(|p| format!(r#"{{"file": "{p}"}}"#))
        .collect();
    format!(
        r#"{{"schemaVersion": 1, "id": "{id}", "version": "1.0.0", "name": "Mod {id}",
        "depends": {{"fabricloader": ">=0.14.0", "minecraft": "~1.20"}},
        "jars": [{}]}}"#,
        jars.join(",")
    )
}

fn opciones() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

/// A jar of ~50 KB with its `fabric.mod.json`, like those in `META-INF/jars`.
fn jar_anidado(id: &str, semilla: u64) -> Vec<u8> {
    let mut z = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    z.start_file("fabric.mod.json", opciones()).unwrap();
    z.write_all(manifiesto(id, &[]).as_bytes()).unwrap();
    z.start_file("data/relleno.bin", opciones()).unwrap();
    z.write_all(&bytes(semilla, 50_000)).unwrap();
    z.finish().unwrap().into_inner()
}

fn crear_jar(path: &Path, i: usize, con_anidados: bool) {
    let id = format!("mod{i:04}");
    let nombres: Vec<String> = if con_anidados {
        (0..ANIDADOS)
            .map(|k| format!("META-INF/jars/{id}-modulo{k}.jar"))
            .collect()
    } else {
        Vec::new()
    };
    let mut z = ZipWriter::new(File::create(path).unwrap());
    z.start_file("fabric.mod.json", opciones()).unwrap();
    z.write_all(manifiesto(&id, &nombres).as_bytes()).unwrap();
    z.start_file("META-INF/MANIFEST.MF", opciones()).unwrap();
    z.write_all(b"Manifest-Version: 1.0\r\n").unwrap();
    for c in 0..CLASES {
        let sub = c % 12;
        z.start_file(
            format!("com/ejemplo/{id}/sub{sub}/Clase{c}.class"),
            opciones(),
        )
        .unwrap();
        z.write_all(&bytes((i * 1000 + c) as u64, 600)).unwrap();
    }
    for (k, nombre) in nombres.iter().enumerate() {
        z.start_file(nombre, opciones()).unwrap();
        z.write_all(&jar_anidado(
            &format!("{id}-modulo{k}"),
            (i * 100 + k) as u64,
        ))
        .unwrap();
    }
    z.finish().unwrap();
}

fn doctor(c: &mut Criterion) {
    let rt = comun::runtime();
    let mut group = c.benchmark_group("doctor");
    group.sample_size(20);
    for n in [50usize, 300] {
        let dir = tempfile::tempdir().unwrap();
        let core = rt.block_on(comun::core_en(dir.path(), true));
        let inst = rt
            .block_on(core.create_instance(NewInstance {
                name: format!("Bench doctor {n}"),
                game: GameVersion {
                    mc: "1.20.1".into(),
                    loader: LoaderKind::Fabric,
                    loader_version: Some("0.16.9".into()),
                    extra: Default::default(),
                },
            }))
            .unwrap();
        let mods = core.instance_game_dir(&inst.id).unwrap().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        for i in 0..n - 1 {
            crear_jar(&mods.join(format!("mod{i:04}.jar")), i, i % CADA == 0);
        }
        // A truncated download.
        std::fs::write(mods.join("roto.jar"), b"PK\x03\x04no es un zip").unwrap();
        // Fills the hash cache and checks that the diagnosis reads the jars.
        let informe = rt.block_on(core.diagnose(&inst.id)).unwrap();
        assert!(
            informe
                .diagnoses
                .iter()
                .any(|d| d.params.values().any(|v| v == "roto.jar")
                    || d.culprit.as_deref() == Some("roto.jar"))
        );

        group.bench_function(BenchmarkId::new("diagnose", n), |b| {
            b.iter(|| rt.block_on(core.diagnose(&inst.id)).unwrap());
        });
    }
    group.finish();
}

criterion_group!(benches, doctor);
criterion_main!(benches);
