//! `shard --offline`: no command opens a connection. The binary runs with the proxy
//! variables pointing to a local port that only counts the connections that reach it
//! (and closes them). Besides counting, what each command returns is checked: that it
//! reached the network point and stopped there (`offline`) and did not finish earlier
//! doing nothing. Account operations, which need secrets, are tested in
//! `offline_sin_red.rs`.

use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Listens on a local port and counts the connections.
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

/// What the command returned: `ok` or the `error` of the failure JSON.
fn resultado(salida: &std::process::Output) -> String {
    if salida.status.success() {
        return "ok".into();
    }
    let json: serde_json::Value =
        serde_json::from_slice(&salida.stdout).unwrap_or(serde_json::Value::Null);
    json["error"]
        .as_str()
        .unwrap_or("sin error JSON")
        .to_owned()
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
    // Instances for the commands that ask for them.
    run(&["instance", "create", "p", "--mc", "1.21.1"]);
    run(&[
        "instance", "create", "f", "--mc", "1.21.1", "--loader", "fabric",
    ]);
    run(&["account", "add-offline", "Steve"]);
    // Two mods in `f`: `sodium.jar` with Modrinth provenance (to look for updates) and
    // `otro.jar` without provenance (to identify it). Without them those commands finish Ok
    // without ever reaching the network.
    let instancia = data.join("instances").join("f");
    let mods = instancia.join("game").join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("sodium.jar"), b"PK\x03\x04sodium").unwrap();
    std::fs::write(mods.join("otro.jar"), b"PK\x03\x04otro").unwrap();
    std::fs::write(
        instancia.join("content.json"),
        r#"{"schema":1,"files":[{"type":"mod","file":"sodium.jar","enabled":true,
        "source":"modrinth","project_id":"AANobbMI","project_name":"Sodium",
        "version_number":"1","sha1":null,"url":null,"category":null}]}"#,
    )
    .unwrap();

    // Each command with what it can return. `offline`: it reached the network and stopped
    // there. `ok`: it is local. What depends on the machine (installed Java, stored
    // CurseForge key, system keyring) admits several answers, but never `network`.
    const OFFLINE: &[&str] = &["offline"];
    const OK: &[&str] = &["ok"];
    let ordenes: &[(&[&str], &[&str])] = &[
        (&["version", "list"], OFFLINE),
        (&["version", "list", "--all"], OFFLINE),
        (&["version", "install", "1.21.1"], OFFLINE),
        (&["version", "install", "1.21.1", "--verify"], OFFLINE),
        (&["loader", "versions", "fabric", "1.21.1"], OFFLINE),
        (&["loader", "versions", "quilt", "1.21.1"], OFFLINE),
        (&["loader", "versions", "forge", "1.21.1"], OFFLINE),
        (&["loader", "versions", "neoforge", "1.21.1"], OFFLINE),
        (&["java", "list"], OK),
        (&["java", "find", "21"], &["ok", "java_required"]),
        (&["java", "install", "21"], OFFLINE),
        (&["content", "search", "sodium"], OFFLINE),
        (
            &["content", "search", "sodium", "--source", "curseforge"],
            &["offline", "curseforge_key_missing", "secrets"],
        ),
        (&["content", "search", "sodium", "--instance", "f"], OFFLINE),
        (
            &[
                "content", "versions", "sodium", "--mc", "1.21.1", "--loader", "fabric",
            ],
            OFFLINE,
        ),
        (&["content", "install", "f", "sodium"], OFFLINE),
        (&["content", "install", "f", "sodium", "--dry-run"], OFFLINE),
        (&["content", "updates", "f"], OFFLINE),
        (&["content", "updates", "f", "--apply"], OFFLINE),
        (&["content", "identify", "f"], OFFLINE),
        (
            &["modpack", "install", "https://example.invalid/pack.mrpack"],
            OFFLINE,
        ),
        (
            &[
                "modpack",
                "install",
                "https://example.invalid/pack.mrpack",
                "--dry-run",
            ],
            OFFLINE,
        ),
        (&["doctor", "f"], OK),
        // Identifies only with the local cache: it does not fail, it warns that there was no
        // network.
        (&["doctor", "f", "--identify"], OK),
        (&["doctor", "f", "--auto", "--dry-run"], OK),
        (&["launch", "p", "--print"], OFFLINE),
        (&["launch", "f", "--print", "--account", "Steve"], OFFLINE),
        (&["horizon", "builds"], OK),
        (&["horizon", "install"], OFFLINE),
        (&["horizon", "install", "--dry-run"], OFFLINE),
        (&["horizon", "create", "H"], OFFLINE),
        (&["update"], OFFLINE),
        (&["update", "--install"], OFFLINE),
        (&["account", "login"], OFFLINE),
        (&["servers", "ping", "127.0.0.1:1"], &["invalid_input"]),
    ];
    for (args, esperado) in ordenes {
        let antes = hits.load(Ordering::SeqCst);
        let salida = shard(data, &proxy, true, args);
        let ahora = hits.load(Ordering::SeqCst);
        let orden = args.join(" ");
        assert_eq!(
            ahora,
            antes,
            "`shard --offline {orden}` abrió {} conexiones",
            ahora - antes
        );
        let obtenido = resultado(&salida);
        assert!(
            esperado.contains(&obtenido.as_str()),
            "`shard --offline {orden}` devolvió `{obtenido}`, se esperaba {esperado:?}"
        );
    }
}

/// The server ping is direct TCP, with no proxy: the proxy counter would not see it.
/// Here the counter is the server being pointed at itself.
#[test]
fn servers_ping_directo_respeta_offline() {
    let (url, hits) = contador();
    let direccion = url.trim_start_matches("http://").to_owned();
    // A proxy that does not count: the ping should not use it, but if it did it would not
    // reach this test's server.
    let (otro_proxy, _) = contador();
    let dir = tempfile::tempdir().unwrap();

    // Control: without `--offline` the direct connection reaches the counter.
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
