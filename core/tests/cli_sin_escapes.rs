//! El texto que viene de la red (MOTD, versión y jugadores de un servidor,
//! notas de `latest.json`) no llega a la terminal con secuencias de escape:
//! un servidor hostil no puede cambiar el título de la ventana ni escribir en
//! el portapapeles. La salida `--json` no cambia: va escapada.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::thread;

use lcore::servers::encode_varint;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Título de ventana, portapapeles (OSC 52) y borrado de pantalla.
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

/// Servidor de Minecraft falso que contesta el ping de lista con `estado`.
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
    leer_paquete(s)?; // petición de estado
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
    assert!(stdout.contains("en línea"), "{stdout}");
    assert!(stdout.contains("Bienvenido"), "{stdout}");
    assert!(stdout.contains("segunda línea"), "{stdout}");
    assert!(stdout.contains("Alex"), "{stdout}");
    assert!(
        !stdout.bytes().any(|b| b == 0x1b),
        "ESC en stdout: {stdout:?}"
    );
    // Ni siquiera la carga de un OSC suelto queda como texto.
    assert!(!stdout.contains("pwned"), "{stdout:?}");
    assert!(!stdout.contains("cm0gLXJm"), "{stdout:?}");
    // Solo el salto de línea de la propia salida: nada de C0 ni C1.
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
