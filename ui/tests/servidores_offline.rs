//! With the core in `--offline`, the UI does not query servers: `ping_statuses` goes through
//! `Core::ping_servers`, which opens no sockets. The counter is the very server being
//! pointed at.

use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lcore::{Core, Options};
use shard_ui::backend::ping_statuses;

/// Listens on a local port and counts the connections (it closes them instantly).
fn contador() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let direccion = listener.local_addr().unwrap().to_string();
    let cuenta = Arc::new(AtomicUsize::new(0));
    let c = cuenta.clone();
    std::thread::spawn(move || {
        for conexion in listener.incoming().flatten() {
            c.fetch_add(1, Ordering::SeqCst);
            drop(conexion);
        }
    });
    (direccion, cuenta)
}

fn abrir(rt: &tokio::runtime::Runtime, dir: &std::path::Path, offline: bool) -> Core {
    rt.block_on(Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        offline,
        secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
        ..Default::default()
    }))
    .unwrap()
}

#[test]
fn con_offline_la_ui_no_hace_ping() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();

    // Control: without `offline` the ping reaches the counter; otherwise, the test proves
    // nothing.
    let (direccion, visto) = contador();
    let online = abrir(&rt, &dir.path().join("online"), false);
    rt.block_on(ping_statuses(&online, std::slice::from_ref(&direccion)));
    assert!(
        visto.load(Ordering::SeqCst) > 0,
        "el contador no ve el ping del modo online"
    );

    let (direccion, visto) = contador();
    let offline = abrir(&rt, &dir.path().join("offline"), true);
    let estados = rt.block_on(ping_statuses(
        &offline,
        &[direccion.clone(), "no.existe:25565".into()],
    ));
    assert_eq!(
        visto.load(Ordering::SeqCst),
        0,
        "con offline se abrió una conexión directa"
    );
    // Each address comes out, in order, as «No responde».
    assert_eq!(estados.len(), 2);
    assert_eq!(estados[0].0, direccion);
    assert_eq!(estados[1].0, "no.existe:25565");
    assert!(estados.iter().all(|(_, s)| !s.online));
}
