//! Pestañas Mundos y Capturas: listar los mundos (leen su `level.dat` y
//! suman su tamaño), leer un `level.dat` suelto y listar las capturas.
//! Todo generado en un tempdir.

mod comun;

use std::collections::HashMap;
use std::path::Path;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use fastnbt::Value;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::world::{read_level, write_level};

/// `level.dat` como el de una 1.20: lo que lee `list_worlds` más etiquetas
/// de relleno (`WorldGenSettings`, `Player`, `GameRules`).
fn level(i: usize) -> Value {
    let texto = |s: &str| Value::String(s.to_owned());
    let reglas: HashMap<String, Value> = (0..40)
        .map(|r| (format!("regla{r}"), texto("true")))
        .collect();
    let version = HashMap::from([
        ("Name".to_owned(), texto("1.20.1")),
        ("Id".to_owned(), Value::Int(3465)),
    ]);
    let jugador = HashMap::from([
        ("Pos".to_owned(), Value::List(vec![Value::Double(12.5); 3])),
        ("Inventory".to_owned(), Value::List(Vec::new())),
        ("XpLevel".to_owned(), Value::Int(i as i32 % 50)),
    ]);
    let data = HashMap::from([
        ("LevelName".to_owned(), texto(&format!("Mundo {i}"))),
        ("GameType".to_owned(), Value::Int(i as i32 % 2)),
        ("Difficulty".to_owned(), Value::Byte((i % 4) as i8)),
        ("hardcore".to_owned(), Value::Byte(0)),
        ("allowCommands".to_owned(), Value::Byte(1)),
        (
            "LastPlayed".to_owned(),
            Value::Long(1_700_000_000_000 + i as i64 * 86_400_000),
        ),
        ("DataVersion".to_owned(), Value::Int(3465)),
        ("Version".to_owned(), Value::Compound(version)),
        ("GameRules".to_owned(), Value::Compound(reglas)),
        ("Player".to_owned(), Value::Compound(jugador)),
    ]);
    Value::Compound(HashMap::from([("Data".to_owned(), Value::Compound(data))]))
}

/// Un mundo con `archivos` regiones de relleno repartidas en `region/`.
fn crear_mundo(saves: &Path, i: usize, archivos: usize) {
    let dir = saves.join(format!("mundo-{i}"));
    let region = dir.join("region");
    std::fs::create_dir_all(&region).unwrap();
    write_level(&dir.join("level.dat"), &level(i)).unwrap();
    for f in 0..archivos {
        std::fs::write(region.join(format!("r.{f}.0.mca")), vec![0u8; 4096]).unwrap();
    }
}

fn mundos(c: &mut Criterion) {
    let rt = comun::runtime();
    let dir = tempfile::tempdir().unwrap();
    let core = rt.block_on(comun::core_en(dir.path(), true));
    let inst = rt
        .block_on(core.create_instance(NewInstance {
            name: "Bench mundos".into(),
            game: GameVersion {
                mc: "1.20.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        }))
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    let saves = game.join("saves");
    // Diez mundos: nueve pequeños y uno de ~2000 archivos, como uno viejo.
    for i in 0..9 {
        crear_mundo(&saves, i, 12);
    }
    crear_mundo(&saves, 9, 2000);
    // Cien capturas (solo cuenta el nombre y los metadatos).
    let capturas = game.join("screenshots");
    std::fs::create_dir_all(&capturas).unwrap();
    for i in 0..100 {
        std::fs::write(
            capturas.join(format!("2026-10-11_13.30.{i:02}.png")),
            [0u8; 64],
        )
        .unwrap();
    }

    // Otra instancia con ocho mundos grandes (3000 archivos cada uno).
    let grandes = rt
        .block_on(core.create_instance(NewInstance {
            name: "Bench mundos grandes".into(),
            game: GameVersion {
                mc: "1.20.1".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        }))
        .unwrap();
    let saves_grandes = core.instance_game_dir(&grandes.id).unwrap().join("saves");
    for i in 0..8 {
        crear_mundo(&saves_grandes, i, 3000);
    }

    let mut group = c.benchmark_group("mundos");
    group.bench_function(BenchmarkId::new("list_worlds", 10), |b| {
        b.iter(|| {
            let mundos = rt.block_on(core.list_worlds(&inst.id)).unwrap();
            assert_eq!(mundos.len(), 10);
            mundos
        });
    });
    group.bench_function(BenchmarkId::new("list_worlds_grandes", 8), |b| {
        b.iter(|| {
            let mundos = rt.block_on(core.list_worlds(&grandes.id)).unwrap();
            assert_eq!(mundos.len(), 8);
            mundos
        });
    });
    group.bench_function(BenchmarkId::new("list_world_names_grandes", 8), |b| {
        b.iter(|| {
            let mundos = rt.block_on(core.list_world_names(&grandes.id)).unwrap();
            assert_eq!(mundos.len(), 8);
            mundos
        });
    });
    let un_level = saves.join("mundo-0").join("level.dat");
    group.bench_function("read_level", |b| b.iter(|| read_level(&un_level).unwrap()));
    group.bench_function(BenchmarkId::new("list_screenshots", 100), |b| {
        b.iter(|| {
            let lista = rt.block_on(core.list_screenshots(&inst.id)).unwrap();
            assert_eq!(lista.len(), 100);
            lista
        });
    });
    group.finish();
}

criterion_group!(benches, mundos);
criterion_main!(benches);
