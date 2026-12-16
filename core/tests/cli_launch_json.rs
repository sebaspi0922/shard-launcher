//! `shard launch <instancia> --json` sin `--detach`: si la CLI deja de esperar
//! al juego (Ctrl+C), stdout lleva igualmente un único documento JSON. Con un
//! Java falso (un script que duerme), sin red.

#![cfg(unix)]

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

/// Pase lo que pase en el test, ni la CLI ni el Java falso se quedan vivos.
struct Procesos {
    cli: Child,
    pidfile: PathBuf,
}

impl Drop for Procesos {
    fn drop(&mut self) {
        if let Some(juego) = std::fs::read_to_string(&self.pidfile)
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok())
        {
            // SAFETY: señal al pid que escribió el juego falso; si ya no
            // existe, kill falla sin más efecto.
            unsafe { libc::kill(juego, libc::SIGKILL) };
        }
        let _ = self.cli.kill();
        let _ = self.cli.wait();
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

    let mut cmd = shard(&data);
    cmd.args(["launch", "falsa"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: solo llama a signal(2), seguro entre fork y exec. Con SIGINT
    // ignorado desde el principio, uno que llegue antes de que la CLI
    // instale su manejador de Ctrl+C no la mata: se reintenta hasta que salga.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut procesos = Procesos {
        cli: cmd.spawn().unwrap(),
        pidfile: pidfile.clone(),
    };
    espera(|| pidfile.exists(), "a que arranque el juego");
    let mut estado = None;
    espera(
        || {
            estado = procesos.cli.try_wait().unwrap();
            if estado.is_none() {
                // SAFETY: señal a un hijo nuestro que aún no hemos recogido.
                unsafe { libc::kill(procesos.cli.id() as i32, libc::SIGINT) };
            }
            estado.is_some()
        },
        "a que la CLI salga",
    );

    let mut stdout = String::new();
    procesos
        .cli
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    assert_eq!(estado.and_then(|e| e.code()), Some(0));
    let docs: Vec<Value> = serde_json::Deserializer::from_str(&stdout)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| panic!("stdout no es JSON ({e}): {stdout:?}"));
    assert_eq!(docs.len(), 1, "stdout: {stdout:?}");
    assert_eq!(docs[0]["instance_id"], "falsa", "{}", docs[0]);
    assert!(docs[0]["game_id"].is_number(), "{}", docs[0]);
}
