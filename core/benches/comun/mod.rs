//! Bench utilities: a network-less core in a tempdir and a runtime like the app's.
//! Everything is generated here; the benches touch neither the network nor `~`.
#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use lcore::instance::{GameVersion, Instance, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use tokio::runtime::Runtime;

/// Two threads, like the `shard-ui` runtime.
pub fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

/// Core over `dir`, with secrets in memory. `offline` avoids all network.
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

/// Creates `n` realistic-looking instances: names with accents, alternating loaders,
/// played worlds and play time. Returns their ids.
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
        // Two out of three have already been played, so the order is not trivial.
        if i % 3 != 0 {
            inst.last_played = Some(1_700_000_000 + (i as i64 * 7919) % 86_400);
            inst.playtime_seconds = (i as u64 * 631) % 40_000;
            core.save_instance(&inst).await.expect("guardar instancia");
        }
        ids.push(inst.id);
    }
    ids
}

/// Fake executable that prints what `java -XshowSettings` would print.
/// Unix only: on other systems it returns `None` and the bench is skipped.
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
