//! `shard launch <instancia> --json` sin `--detach`: si la CLI deja de esperar
//! al juego (Ctrl+C), stdout lleva igualmente un único documento JSON. Con un
//! Java falso (un script que duerme), sin red.

#![cfg(unix)]

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha1::{Digest, Sha1};

fn shard(data: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_shard"));
    c.arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off");
    c
}

fn ok(data: &Path, args: &[&str]) {
    let out = shard(data).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "shard {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn escribe(path: &Path, datos: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, datos).unwrap();
}

/// Una versión vanilla ya instalada, sin librerías ni assets que bajar.
fn instala_version_falsa(data: &Path) {
    let cliente: &[u8] = b"jar del cliente";
    let indice = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let sha1 = |b: &[u8]| hex::encode(Sha1::digest(b));
    let url = "http://sin-red.invalid/x";
    escribe(&data.join("assets/indexes/falso.json"), &indice);
    escribe(&data.join("versions/falso/falso.jar"), cliente);
    escribe(
        &data.join("versions/falso/falso.json"),
        &serde_json::to_vec(&json!({
            "id": "falso",
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name}",
            "downloads": { "client": { "url": url, "sha1": sha1(cliente), "size": cliente.len() } },
            "assetIndex": { "id": "falso", "url": url, "sha1": sha1(&indice), "size": indice.len() },
            "libraries": []
        }))
        .unwrap(),
    );
}

fn espera(mut cond: impl FnMut() -> bool, que: &str) {
    let limite = Instant::now() + Duration::from_secs(60);
    while !cond() {
        assert!(Instant::now() < limite, "tiempo agotado esperando {que}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn ctrl_c_mientras_el_juego_sigue_deja_un_documento() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let tmp = dir.path();
    instala_version_falsa(&data);

    // Java falso: anota su pid y se queda dormido.
    let pidfile = tmp.join("juego.pid");
    let java = tmp.join("java");
    escribe(
        &java,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 120\n",
            pidfile.display()
        )
        .as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    ok(&data, &["account", "add-offline", "Jugador"]);
    ok(&data, &["instance", "create", "Falsa", "--mc", "falso"]);
    ok(
        &data,
        &[
            "instance",
            "set",
            "falsa",
            "java-path",
            java.to_str().unwrap(),
        ],
    );

    let mut cli = shard(&data)
        .args(["launch", "falsa"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    espera(|| pidfile.exists(), "a que arranque el juego");
    // La CLI instala el manejador de Ctrl+C justo después de lanzar.
    std::thread::sleep(Duration::from_secs(1));
    // SAFETY: señal a un proceso hijo nuestro, aún vivo.
    unsafe { libc::kill(cli.id() as i32, libc::SIGINT) };
    let mut estado = None;
    espera(
        || {
            estado = cli.try_wait().unwrap();
            estado.is_some()
        },
        "a que la CLI salga",
    );

    let mut stdout = String::new();
    cli.stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    let juego: i32 = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: el pid lo escribió el juego falso, que sigue dormido.
    unsafe { libc::kill(juego, libc::SIGKILL) };

    assert_eq!(estado.and_then(|e| e.code()), Some(0));
    let docs: Vec<Value> = serde_json::Deserializer::from_str(&stdout)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| panic!("stdout no es JSON ({e}): {stdout:?}"));
    assert_eq!(docs.len(), 1, "stdout: {stdout:?}");
    assert_eq!(docs[0]["instance_id"], "falsa", "{}", docs[0]);
    assert!(docs[0]["game_id"].is_number(), "{}", docs[0]);
}
