//! `shard --offline`: ninguna orden abre una conexión. El binario corre con
//! las variables de proxy apuntando a un puerto local que solo cuenta las
//! conexiones que le llegan (y las cierra). Las operaciones de cuenta, que
//! necesitan secretos, se prueban en `offline_sin_red.rs`.

use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Escucha en un puerto local y cuenta las conexiones.
fn contador() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let cuenta = Arc::new(AtomicUsize::new(0));
    let c = cuenta.clone();
    std::thread::spawn(move || {
        for conexion in listener.incoming().flatten() {
            c.fetch_add(1, Ordering::SeqCst);
            drop(conexion);
        }
    });
    (url, cuenta)
}

fn shard(data: &Path, proxy: &str, offline: bool, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir").arg(data);
    if offline {
        cmd.arg("--offline");
    }
    cmd.arg("--json").args(args);
    cmd.env_remove("SHARD_DATA_DIR")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env("RUST_LOG", "off");
    for var in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        cmd.env(var, proxy);
    }
    cmd.output().expect("arranca shard")
}

#[test]
fn el_contador_ve_la_red_sin_offline() {
    let (proxy, hits) = contador();
    let dir = tempfile::tempdir().unwrap();
    shard(dir.path(), &proxy, false, &["version", "list"]);
    assert!(hits.load(Ordering::SeqCst) > 0, "el contador no ve la red");
}

#[test]
fn con_offline_ninguna_orden_abre_conexiones() {
    let (proxy, hits) = contador();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let run = |args: &[&str]| {
        shard(data, &proxy, true, args);
        hits.load(Ordering::SeqCst)
    };
    // Instancias para las órdenes que las piden.
    run(&["instance", "create", "p", "--mc", "1.21.1"]);
    run(&[
        "instance", "create", "f", "--mc", "1.21.1", "--loader", "fabric",
    ]);
    run(&["account", "add-offline", "Steve"]);

    let ordenes: &[&[&str]] = &[
        &["version", "list"],
        &["version", "list", "--all"],
        &["version", "install", "1.21.1"],
        &["version", "install", "1.21.1", "--verify"],
        &["loader", "versions", "fabric", "1.21.1"],
        &["loader", "versions", "quilt", "1.21.1"],
        &["loader", "versions", "forge", "1.21.1"],
        &["loader", "versions", "neoforge", "1.21.1"],
        &["java", "list"],
        &["java", "find", "21"],
        &["java", "install", "21"],
        &["content", "search", "sodium"],
        &["content", "search", "sodium", "--source", "curseforge"],
        &["content", "search", "sodium", "--instance", "f"],
        &[
            "content", "versions", "sodium", "--mc", "1.21.1", "--loader", "fabric",
        ],
        &["content", "install", "f", "sodium"],
        &["content", "install", "f", "sodium", "--dry-run"],
        &["content", "updates", "f"],
        &["content", "updates", "f", "--apply"],
        &["content", "identify", "f"],
        &["modpack", "install", "https://example.invalid/pack.mrpack"],
        &[
            "modpack",
            "install",
            "https://example.invalid/pack.mrpack",
            "--dry-run",
        ],
        &["doctor", "f"],
        &["doctor", "f", "--identify"],
        &["doctor", "f", "--auto", "--dry-run"],
        &["launch", "p", "--print"],
        &["launch", "f", "--print", "--account", "Steve"],
        &["horizon", "builds"],
        &["horizon", "install"],
        &["horizon", "install", "--dry-run"],
        &["horizon", "create", "H"],
        &["update"],
        &["update", "--install"],
        &["account", "login"],
        &["servers", "ping", "127.0.0.1:1"],
    ];
    for args in ordenes {
        let antes = hits.load(Ordering::SeqCst);
        let ahora = run(args);
        assert_eq!(
            ahora,
            antes,
            "`shard --offline {}` abrió {} conexiones",
            args.join(" "),
            ahora - antes
        );
    }
}

/// El ping de servidores es TCP directo, sin proxy: el contador de proxy no lo
/// vería. Aquí el contador es el propio servidor al que se apunta.
#[test]
fn servers_ping_directo_respeta_offline() {
    let (url, hits) = contador();
    let direccion = url.trim_start_matches("http://").to_owned();
    // Un proxy que no cuenta: el ping no debería usarlo, pero si lo hiciera no
    // llegaría al servidor de este test.
    let (otro_proxy, _) = contador();
    let dir = tempfile::tempdir().unwrap();

    // Control: sin `--offline` la conexión directa llega al contador.
    shard(
        dir.path(),
        &otro_proxy,
        false,
        &["servers", "ping", &direccion],
    );
    assert!(
        hits.load(Ordering::SeqCst) > 0,
        "el control no ve el ping directo"
    );

    let antes = hits.load(Ordering::SeqCst);
    let salida = shard(
        dir.path(),
        &otro_proxy,
        true,
        &["servers", "ping", &direccion],
    );
    assert!(!salida.status.success(), "el ping con --offline no falla");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        antes,
        "`shard --offline servers ping` abrió una conexión directa"
    );
}
