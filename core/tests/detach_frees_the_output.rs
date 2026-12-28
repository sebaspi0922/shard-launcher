//! `shard launch --detach` for a program that reads its output to the end (`$x = shard …` in
//! PowerShell, `subprocess.run(capture_output=True)`): the output ends with the CLI, not when the
//! game closes.
//!
//! `harness = false`: this same binary is the fake game (Java), so it also runs on Windows.

mod comun;

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use comun::{sha1_hex, write};
use serde_json::{Value, json};

const TEST: &str = "the_output_ends_with_the_cli_and_not_with_the_game";
const MAIN_CLASS: &str = "net.minecraft.client.main.Main";
/// In the game folder: the fake game closes when it is there or after [`GAME_LASTS`].
const CLOSE: &str = "close";
const GAME_LASTS: Duration = Duration::from_secs(15);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == MAIN_CLASS) {
        let opened = Instant::now();
        while !Path::new(CLOSE).exists() && opened.elapsed() < GAME_LASTS {
            std::thread::sleep(Duration::from_millis(50));
        }
        return;
    }
    if comun::pruebas_pedidas(&args[1..], &[TEST]).is_empty() {
        return;
    }
    the_output_ends_with_the_cli_and_not_with_the_game();
    println!("test {TEST} ... ok");
}

fn shard(data: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_shard"));
    c.arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json"])
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off");
    c
}

fn ok(data: &Path, args: &[&str]) {
    let out = shard(data, args).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "shard {args:?}: {stderr}");
}

/// Version already installed, with no libraries or assets to download.
fn install_fake_version(data: &Path) {
    let client: &[u8] = b"client jar";
    let index = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let url = "http://no-network.invalid/x";
    let version = json!({
        "id": "fake",
        "mainClass": MAIN_CLASS,
        "minecraftArguments": "--username ${auth_player_name}",
        "downloads": { "client": { "url": url, "sha1": sha1_hex(client), "size": client.len() } },
        "assetIndex": { "id": "fake", "url": url, "sha1": sha1_hex(&index), "size": index.len() },
        "libraries": []
    });
    write(data.join("assets/indexes/fake.json"), &index);
    write(data.join("versions/fake/fake.jar"), client);
    write(
        data.join("versions/fake/fake.json"),
        serde_json::to_vec(&version).unwrap(),
    );
}

fn the_output_ends_with_the_cli_and_not_with_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    install_fake_version(&data);
    let java = std::env::current_exe().unwrap();
    let java = java.to_str().unwrap();
    ok(&data, &["account", "add-offline", "Player"]);
    ok(&data, &["instance", "create", "Fake", "--mc", "fake"]);
    ok(&data, &["instance", "set", "fake", "java-path", java]);

    let mut cli = shard(&data, &["launch", "fake", "--detach"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut output = cli.stdout.take().unwrap();
    let status = cli.wait().unwrap();
    let exited = Instant::now();
    let mut text = String::new();
    output.read_to_string(&mut text).unwrap();
    let waited = exited.elapsed();

    // The game closes before its folder is deleted.
    write(data.join("instances/fake/game").join(CLOSE), b"");
    std::thread::sleep(Duration::from_millis(500));
    assert!(status.success(), "{text}");
    let info: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(info["instance_id"], "fake", "{info}");
    assert!(
        waited < Duration::from_secs(5),
        "the output ended {waited:?} after the CLI exited: the game kept it open"
    );
}
