//! Text that comes from the network (MOTD, server version and players, notes from
//! `latest.json`) does not reach the terminal with escape sequences: a hostile server
//! cannot change the window title or write to the clipboard. The `--json` output does
//! not change: it is escaped.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::thread;

use lcore::servers::encode_varint;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Window title, clipboard (OSC 52) and screen clear.
const TITULO: &str = "\u{1b}]0;pwned\u{7}";
const PORTAPAPELES: &str = "\u{1b}]52;c;cm0gLXJmIH4=\u{1b}\\";
const BORRAR: &str = "\u{1b}[2J";

fn shard(data: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir")
        .arg(data)
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env_remove("APPIMAGE")
        .env("RUST_LOG", "off");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("arranca shard")
}

fn leer_varint(s: &mut TcpStream) -> Option<i32> {
    let (mut valor, mut desplazo) = (0u32, 0);
    loop {
        let mut b = [0u8];
        s.read_exact(&mut b).ok()?;
        valor |= u32::from(b[0] & 0x7f) << desplazo;
        if b[0] & 0x80 == 0 {
            return Some(valor as i32);
        }
        desplazo += 7;
        if desplazo > 28 {
            return None;
        }
    }
}

fn leer_paquete(s: &mut TcpStream) -> Option<Vec<u8>> {
    let largo = leer_varint(s)?;
    let mut cuerpo = vec![0u8; usize::try_from(largo).ok()?];
    s.read_exact(&mut cuerpo).ok()?;
    Some(cuerpo)
}

fn paquete(cuerpo: &[u8]) -> Vec<u8> {
    let mut out = encode_varint(cuerpo.len() as i32);
    out.extend_from_slice(cuerpo);
    out
}

/// Fake Minecraft server that answers the list ping with `estado`.
fn servidor_falso(estado: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let direccion = listener.local_addr().unwrap().to_string();
    let texto = estado.to_string();
    thread::spawn(move || {
        while let Ok((mut s, _)) = listener.accept() {
            let texto = texto.clone();
            thread::spawn(move || {
                let _ = atender(&mut s, &texto);
            });
        }
    });
    direccion
}

fn atender(s: &mut TcpStream, texto: &str) -> Option<()> {
    leer_paquete(s)?; // handshake
    leer_paquete(s)?; // status request
    let mut cuerpo = vec![0x00];
    cuerpo.extend(encode_varint(texto.len() as i32));
    cuerpo.extend_from_slice(texto.as_bytes());
    s.write_all(&paquete(&cuerpo)).ok()?;
    let ping = leer_paquete(s)?; // 0x01 + 8 bytes
    s.write_all(&paquete(&ping)).ok()
}

fn estado_hostil() -> Value {
    json!({
        "version": {"name": format!("Paper{TITULO} 1.21"), "protocol": 767},
        "players": {
            "max": 20,
            "online": 1,
            "sample": [{"name": format!("Alex{PORTAPAPELES}"), "id": "00000000-0000-0000-0000-000000000001"}]
        },
        "description": {"text": format!("Bienvenido {TITULO}{BORRAR}\u{7}\r\u{8}\u{9b}31m al server\nsegunda línea")},
    })
}

#[test]
fn el_ping_no_imprime_escapes_del_servidor() {
    let dir = tempfile::tempdir().unwrap();
    let direccion = servidor_falso(estado_hostil());
    let out = shard(dir.path(), &["servers", "ping", &direccion], &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("UTF-8");
    assert!(stdout.contains("online"), "{stdout}");
    assert!(stdout.contains("Bienvenido"), "{stdout}");
    assert!(stdout.contains("segunda línea"), "{stdout}");
    assert!(stdout.contains("Alex"), "{stdout}");
    assert!(
        !stdout.bytes().any(|b| b == 0x1b),
        "ESC en stdout: {stdout:?}"
    );
    // Not even the payload of a lone OSC stays as text.
    assert!(!stdout.contains("pwned"), "{stdout:?}");
    assert!(!stdout.contains("cm0gLXJm"), "{stdout:?}");
    // Only the newline of the output itself: no C0 or C1 at all.
    assert!(
        !stdout.chars().any(|c| c.is_control() && c != '\n'),
        "{stdout:?}"
    );
}

#[test]
fn la_salida_json_sigue_escapada_y_completa() {
    let dir = tempfile::tempdir().unwrap();
    let direccion = servidor_falso(estado_hostil());
    let out = shard(dir.path(), &["--json", "servers", "ping", &direccion], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!out.stdout.contains(&0x1b), "JSON sin escapar");
    let v: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let motd = v[0]["motd_plain"].as_str().unwrap();
    assert!(
        motd.contains(TITULO),
        "el contrato JSON no cambia: {motd:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn las_notas_de_la_release_no_imprimen_escapes() {
    let servidor = MockServer::start().await;
    let manifiesto = json!({
        "schema": 1,
        "version": "9.9.9",
        "notes": format!("Novedades{TITULO}{BORRAR}\nsegunda línea{PORTAPAPELES}"),
        "files": {},
    });
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(manifiesto))
        .mount(&servidor)
        .await;
    let url = format!("{}/latest.json", servidor.uri());
    let dir = tempfile::tempdir().unwrap();
    let datos = dir.path().to_owned();
    let out = tokio::task::spawn_blocking(move || {
        shard(
            &datos,
            &["update", "--current", "0.0.1"],
            &[("SHARD_UPDATE_URL", &url)],
        )
    })
    .await
    .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("UTF-8");
    assert!(stdout.contains("9.9.9"), "{stdout}");
    assert!(stdout.contains("Novedades"), "{stdout}");
    assert!(stdout.contains("segunda línea"), "{stdout}");
    assert!(
        !stdout.chars().any(|c| c.is_control() && c != '\n'),
        "{stdout:?}"
    );
    assert!(!stdout.contains("pwned"), "{stdout:?}");
}

/// A name with characters that are not text, and a line break.
fn odd(name: &str) -> String {
    format!("{name}{TITULO}{PORTAPAPELES}{BORRAR}\u{9b}31m\r\nsecond-line")
}

/// The least a `level.dat` needs: `Data.LevelName`.
fn level_dat(name: &str) -> Vec<u8> {
    let text = |s: &str| [&u16::try_from(s.len()).unwrap().to_be_bytes(), s.as_bytes()].concat();
    let nbt = [
        vec![10, 0, 0, 10],
        text("Data"),
        vec![8],
        text("LevelName"),
        text(name),
        vec![0, 0],
    ]
    .concat();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&nbt).unwrap();
    gz.finish().unwrap()
}

fn mrpack(path: &Path, game: &str, file: &str) {
    let index = json!({
        "formatVersion": 1, "game": game, "versionId": "1", "name": odd("Pack"),
        "files": [{
            "path": format!("mods/{file}.jar"),
            "hashes": {"sha1": "a".repeat(40), "sha512": "b".repeat(128)},
            "downloads": ["https://example.test/x"], "fileSize": 1,
        }],
        "dependencies": {"minecraft": "1.21.1"},
    });
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("modrinth.index.json", options).unwrap();
    zip.write_all(index.to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
}

/// An instance with those names in everything that has one.
fn seed_names(data: &Path) {
    let instance = data.join("instances/base");
    let write = |path: std::path::PathBuf, bytes: &[u8]| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    // As an earlier Shard saved it, with the name of the modpack as it came.
    let record = json!({
        "schema": 1, "id": "base", "name": odd("Base"), "created_at": 1,
        "game": {"mc": "1.21.1", "loader": "fabric", "loader_version": odd("0.16")},
    });
    write(
        instance.join("instance.json"),
        record.to_string().as_bytes(),
    );
    let game = instance.join("game");
    write(game.join("saves/w/level.dat"), &level_dat(&odd("World")));
    write(game.join("saves/other/level.dat"), &level_dat("Other"));
    // Windows does not take these names.
    if cfg!(unix) {
        let folder = game.join("saves").join(odd("Folder"));
        write(folder.join("level.dat"), &level_dat("In a folder"));
        let pack = game.join("saves/w/datapacks").join(odd("Datapack"));
        write(pack.join("pack.mcmeta"), b"{}");
        write(game.join("screenshots").join(odd("Shot") + ".png"), b"x");
        write(game.join("mods").join(odd("Jar") + ".jar"), b"x");
    }
    write(
        game.join("crash-reports/crash-1.txt"),
        format!(
            "---- Minecraft Crash Report ----\nDescription: {}\n\tat made.Up(Up.java:1)",
            odd("Crash")
        )
        .as_bytes(),
    );
}

/// Names in every order that shows them, and in both outputs.
#[test]
fn names_are_shown_as_one_clean_line() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let copy = dir.path().join("json");
    seed_names(&data);
    seed_names(&copy);
    let modpack = |name: &str, game: &str, file: &str| {
        let path = dir.path().join(name);
        mrpack(&path, game, file);
        path.to_str().unwrap().to_owned()
    };
    let pack = &modpack("p.mrpack", "minecraft", "sodium");
    let bad = &modpack("b.mrpack", "minecraft", &odd("Mod"));
    let other = &modpack("o.mrpack", &odd("Tetris"), "sodium");

    // What each order has to show, and whether that name is in Windows too.
    let orders: &[(&[&str], &str, bool)] = &[
        (&["instance", "list"], "Base", true),
        (&["instance", "show", "base"], "Base", true),
        (&["world", "list", "base"], "World", true),
        (&["world", "list", "base"], "Folder", false),
        (
            &["world", "set", "base", "w", "--cheats", "true"],
            "World",
            true,
        ),
        (
            &["world", "rename", "base", "other", &odd("Renamed")],
            "Renamed",
            true,
        ),
        (&["datapack", "list", "base", "w"], "Datapack", false),
        (
            &["datapack", "disable", "base", "w", &odd("Datapack")],
            "Datapack",
            false,
        ),
        (
            &["datapack", "remove", "base", "w", &odd("Datapack")],
            "Datapack",
            false,
        ),
        (&["screenshot", "list", "base"], "Shot", false),
        (&["content", "list", "base"], "Jar", false),
        (&["doctor", "base"], "Jar", false),
        (&["logs", "base", "--crash"], "Crash", true),
        (&["logs", "base", "--crash"], "at made.Up(", true),
        (
            &["backup", "create", "base", "--label", &odd("Label")],
            "",
            true,
        ),
        (&["backup", "list", "base"], "Label", true),
        (&["modpack", "install", pack, "--dry-run"], "Pack", true),
        (&["modpack", "install", bad], "Mod", true),
        (&["modpack", "install", other], "Tetris", true),
        (
            &["world", "delete", "base", &odd("Folder")],
            "Folder",
            false,
        ),
        (
            &["world", "delete", "base", &odd("Folder"), "--yes"],
            "Folder",
            false,
        ),
        (
            &["world", "delete", "base", &odd("Gone"), "--yes"],
            "Gone",
            true,
        ),
        (&["instance", "delete", "base"], "Base", true),
        (&["instance", "trash"], "Base", true),
    ];
    let mut wrong = Vec::new();
    for (args, shown, everywhere) in orders {
        if cfg!(windows) && !everywhere {
            continue;
        }
        for json in [false, true] {
            let mut all = vec!["--offline"];
            if json {
                all.push("--json");
            }
            all.extend(*args);
            let out = shard(if json { &copy } else { &data }, &all, &[]);
            let (stdout, stderr) = (
                String::from_utf8(out.stdout).expect("UTF-8"),
                // The progress is written over itself, with texts of Shard.
                String::from_utf8(out.stderr)
                    .expect("UTF-8")
                    .replace("\rbackup: ", "backup: "),
            );
            let both = format!("{stdout}{stderr}");
            if both
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            {
                wrong.push(format!("{all:?}: {both:?}"));
            }
            if !both.contains(shown) {
                wrong.push(format!("{all:?} does not show {shown}: {both}"));
            }
            if both.contains("at made.Up(") && !json && args.contains(&"logs") {
                assert!(
                    both.contains("\n\tat made.Up("),
                    "the tab is lost: {both:?}"
                );
            }
            let row = args.contains(&"list") && !json;
            if row && both.lines().any(|l| l.starts_with("second-line")) {
                wrong.push(format!("{all:?} shows a row that is not there: {both:?}"));
            }
            if json && !stdout.is_empty() {
                serde_json::from_str::<Value>(&stdout).unwrap_or_else(|e| panic!("{all:?}: {e}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
