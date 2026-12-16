//! Utilidades de los benches: núcleo sin red en un tempdir y un runtime como
//! el de la app. Todo se genera aquí; los benches no tocan red ni `~`.
#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use lcore::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use tokio::runtime::Runtime;

/// Dos hilos, como el runtime de `shard-ui`.
pub fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

/// Núcleo sobre `dir`, con secretos en memoria. `offline` evita toda red.
pub async fn core_en(dir: &Path, offline: bool) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline,
        ..Options::default()
    })
    .await
    .expect("abrir el núcleo")
}

/// Crea `n` instancias de aspecto real: nombres con tildes, loaders
/// alternados, partidas jugadas y tiempo de juego. Devuelve sus ids.
pub async fn crear_instancias(core: &Core, n: usize) -> Vec<String> {
    let loaders = [
        (LoaderKind::Vanilla, None),
        (LoaderKind::Fabric, Some("0.16.9")),
        (LoaderKind::NeoForge, Some("21.1.77")),
        (LoaderKind::Forge, Some("47.2.0")),
    ];
    let mut ids = Vec::with_capacity(n);
    for i in 0..n {
        let (loader, version) = loaders[i % loaders.len()];
        let mut inst: Instance = core
            .create_instance(NewInstance {
                name: format!("Instancia número {i:04} ñandú"),
                game: GameVersion {
                    mc: "1.20.1".into(),
                    loader,
                    loader_version: version.map(str::to_owned),
                    extra: Default::default(),
                },
            })
            .await
            .expect("crear instancia");
        // Dos de cada tres ya se han jugado, para que el orden no sea trivial.
        if i % 3 != 0 {
            inst.last_played = Some(1_700_000_000 + (i as i64 * 7919) % 86_400);
            inst.playtime_seconds = (i as u64 * 631) % 40_000;
            core.save_instance(&inst).await.expect("guardar instancia");
        }
        ids.push(inst.id);
    }
    ids
}

/// Ejecutable falso que imprime lo que imprimiría `java -XshowSettings`.
/// Solo en Unix: en otros sistemas devuelve `None` y el bench se salta.
#[cfg(unix)]
pub fn java_falsa(path: &Path, version: &str) -> Option<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let script = format!(
        "#!/bin/sh\necho 'Property settings:' >&2\necho '    java.vendor = Bench' >&2\necho '    java.version = {version}' >&2\n"
    );
    std::fs::write(path, script).ok()?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).ok()
}

#[cfg(not(unix))]
pub fn java_falsa(_path: &Path, _version: &str) -> Option<()> {
    None
}
