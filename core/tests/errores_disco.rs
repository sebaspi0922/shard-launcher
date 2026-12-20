//! Disk errors seen from the CLI: a data folder without write permission gives `io`
//! with cause `permission_denied` and a message in Spanish.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use serde_json::Value;

#[test]
fn carpeta_de_datos_sin_permiso() {
    // root skips permissions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(&data)
        .args([
            "--offline",
            "--json",
            "instance",
            "create",
            "Prueba",
            "--mc",
            "1.21.1",
        ])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard");
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();

    let body: Value = serde_json::from_slice(&out.stdout).expect("JSON de error");
    assert_eq!(out.status.code(), Some(1), "{body}");
    assert_eq!(body["error"], "io", "{body}");
    assert_eq!(body["cause"], "permission_denied", "{body}");
    let message = body["message"].as_str().unwrap();
    assert!(message.starts_with("no permission"), "{message}");
    assert!(message.contains(&data.display().to_string()), "{message}");
    assert!(!message.contains("os error"), "{message}");
    assert!(
        body["detail"].as_str().unwrap().contains("os error"),
        "{body}"
    );
}
