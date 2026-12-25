//! `shard launch --detach` for a program that reads its output to the end (`$x = shard …` in
//! PowerShell, `subprocess.run(capture_output=True)`): it gets the end of the output when the
//! CLI exits, not when the game closes.
//!
//! `harness = false`: this same binary is the fake game (Java), so it also runs on Windows.

mod comun;

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use comun::{sha1_hex, write};
use serde_json::{Value, json};

const PRUEBA: &str = "la_salida_acaba_con_la_cli_y_no_con_el_juego";
const CLASE: &str = "net.minecraft.client.main.Main";
const DURACION_JUEGO: Duration = Duration::from_secs(20);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == CLASE) {
        std::thread::sleep(DURACION_JUEGO);
        return;
    }
    if comun::pruebas_pedidas(&args[1..], &[PRUEBA]).is_empty() {
        return;
    }
    la_salida_acaba_con_la_cli_y_no_con_el_juego();
    println!("test {PRUEBA} ... ok");
}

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

fn la_salida_acaba_con_la_cli_y_no_con_el_juego() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    // Vanilla version already installed, with no libraries or assets to download.
    let cliente: &[u8] = b"jar del cliente";
    let indice = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let url = "http://sin-red.invalid/x";
    write(data.join("assets/indexes/falso.json"), &indice);
    write(data.join("versions/falso/falso.jar"), cliente);
    write(
        data.join("versions/falso/falso.json"),
        serde_json::to_vec(&json!({
            "id": "falso",
            "mainClass": CLASE,
            "minecraftArguments": "--username ${auth_player_name}",
            "downloads": { "client": { "url": url, "sha1": sha1_hex(cliente), "size": cliente.len() } },
            "assetIndex": { "id": "falso", "url": url, "sha1": sha1_hex(&indice), "size": indice.len() },
            "libraries": []
        }))
        .unwrap(),
    );
    let java = std::env::current_exe().unwrap();
    ok(&data, &["account", "add-offline", "Jugador"]);
    ok(&data, &["instance", "create", "Falsa", "--mc", "falso"]);
    ok(
        &data,
        &["instance", "set", "falsa", "java-path", java.to_str().unwrap()],
    );

    let mut cli = shard(&data)
        .args(["launch", "falsa", "--detach"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut salida = cli.stdout.take().unwrap();
    let estado = cli.wait().unwrap();
    let ha_salido = Instant::now();
    let mut texto = String::new();
    salida.read_to_string(&mut texto).unwrap();
    let espera = ha_salido.elapsed();

    // The game was still open, and closes on its own: the folder can be deleted.
    let info: Value = serde_json::from_str(&texto).unwrap();
    std::thread::sleep((DURACION_JUEGO + Duration::from_secs(2)).saturating_sub(espera));
    assert!(estado.success(), "{texto}");
    assert_eq!(info["instance_id"], "falsa", "{info}");
    assert!(
        espera < Duration::from_secs(5),
        "the output ended {espera:?} after the CLI exited: the game kept it open"
    );
}
