//! Sin certificados del sistema: las órdenes sin red funcionan y las de red
//! dicen qué pasa. `SSL_CERT_FILE`/`SSL_CERT_DIR` apuntando a nada hacen que
//! rustls-platform-verifier no cargue ningún certificado (solo Linux).
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn shard(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("SSL_CERT_FILE", "/nonexistent")
        .env("SSL_CERT_DIR", "/nonexistent")
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard")
}

#[test]
fn sin_certificados_las_ordenes_sin_red_funcionan() {
    let dir = tempfile::tempdir().unwrap();
    let out = shard(dir.path(), &["paths"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = shard(dir.path(), &["--offline", "--json", "instance", "list"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn sin_certificados_una_orden_de_red_explica_que_hacer() {
    let dir = tempfile::tempdir().unwrap();
    let out = shard(dir.path(), &["--json", "version", "list"]);
    assert_eq!(out.status.code(), Some(5));
    let body: Value = serde_json::from_slice(&out.stdout).expect("JSON de error");
    assert_eq!(body["error"], "network", "{body}");
    assert_eq!(body["exit_code"], 5);
    assert_eq!(body["cause"], "no_ca_certs", "{body}");
    let message = body["message"].as_str().unwrap();
    assert!(message.contains("ca-certificates"), "{message}");
    assert!(
        body["detail"]
            .as_str()
            .is_some_and(|d| d.contains("CA certificates")),
        "{body}"
    );

    // En texto, el mensaje claro; con -v, también el detalle técnico.
    let out = shard(dir.path(), &["-v", "version", "list"]);
    assert_eq!(out.status.code(), Some(5));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error: no se pudieron cargar los certificados"), "{stderr}");
    assert!(stderr.contains("detalle: "), "{stderr}");
}
