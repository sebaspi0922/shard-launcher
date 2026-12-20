//! Without system certificates: commands that need no network work and the ones that do
//! say what is happening. `SSL_CERT_FILE`/`SSL_CERT_DIR` pointing to nothing make
//! rustls-platform-verifier load no certificates at all (Linux only).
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

    // In text, the clear message; with -v, also the technical detail.
    let out = shard(dir.path(), &["-v", "version", "list"]);
    assert_eq!(out.status.code(), Some(5));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("error: could not load the system certificates"),
        "{stderr}"
    );
    assert!(stderr.contains("detail: "), "{stderr}");
}

/// Where certificates come from (or not): none of the three loads one.
#[derive(Debug, Clone, Copy)]
enum Certs {
    /// `SSL_CERT_FILE` and `SSL_CERT_DIR` set to paths that do not exist.
    Nada,
    /// `SSL_CERT_FILE` set to a file with garbage.
    Basura,
    /// `SSL_CERT_DIR` set to an empty folder.
    Vacio,
}

#[derive(Debug, Clone, Copy)]
enum Orden {
    Paths,
    InstanciasSinRed,
    InstanciasConRedPermitida,
    VersionesSinRed,
    VersionesConRed,
}

fn shard_con(data: &Path, certs: Certs, args: &[&str]) -> Output {
    let basura = data.join("basura.pem");
    std::fs::write(&basura, "esto no es un certificado\n").unwrap();
    let vacio = data.join("certs-vacio");
    std::fs::create_dir_all(&vacio).unwrap();
    let (file, dir) = match certs {
        Certs::Nada => ("/nonexistent".into(), "/nonexistent".into()),
        Certs::Basura => (basura, "/nonexistent".into()),
        Certs::Vacio => ("/nonexistent".into(), vacio),
    };
    Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("SSL_CERT_FILE", file)
        .env("SSL_CERT_DIR", dir)
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard")
}

const CERTS: [Certs; 3] = [Certs::Nada, Certs::Basura, Certs::Vacio];

const ORDENES: [Orden; 5] = [
    Orden::Paths,
    Orden::InstanciasSinRed,
    Orden::InstanciasConRedPermitida,
    Orden::VersionesSinRed,
    Orden::VersionesConRed,
];

/// With no certificate loaded (in whatever way), what does not use the network
/// succeeds, and of what does use it only the request fails: with
/// `no_ca_certs`, and with `--offline` it is "no connection" ("sin conexión"), not a
/// network error. All 15 combinations are tested (3 ways of having no certificates
/// times 5 commands), not a sample.
#[test]
fn sin_certificados_solo_falla_la_peticion_real() {
    for certs in CERTS {
        for orden in ORDENES {
            let caso = format!("{certs:?} + {orden:?}");
            let dir = tempfile::tempdir().unwrap();
            let args: &[&str] = match orden {
                Orden::Paths => &["paths"],
                Orden::InstanciasSinRed => &["--offline", "--json", "instance", "list"],
                Orden::InstanciasConRedPermitida => &["--json", "instance", "list"],
                Orden::VersionesSinRed => &["--offline", "--json", "version", "list"],
                Orden::VersionesConRed => &["--json", "version", "list"],
            };
            let out = shard_con(dir.path(), certs, args);
            let stderr = String::from_utf8_lossy(&out.stderr);
            match orden {
                Orden::Paths | Orden::InstanciasSinRed | Orden::InstanciasConRedPermitida => {
                    assert_eq!(out.status.code(), Some(0), "{caso}: {stderr}");
                }
                Orden::VersionesSinRed | Orden::VersionesConRed => {
                    let body: Value = serde_json::from_slice(&out.stdout).expect("JSON de error");
                    let (error, causa) = match orden {
                        Orden::VersionesSinRed => ("offline", Value::Null),
                        _ => ("network", Value::from("no_ca_certs")),
                    };
                    assert_eq!(body["error"], error, "{caso}: {body}");
                    assert_eq!(body["cause"], causa, "{caso}: {body}");
                    assert_eq!(out.status.code(), Some(5), "{caso}");
                    if error == "network" {
                        // The message explains what to do, not just the cause.
                        let msg = body["message"].as_str().unwrap_or_default();
                        assert!(msg.contains("certificates"), "{caso}: {body}");
                        assert!(
                            msg.contains("ca-certificates") || msg.contains("root certificates"),
                            "{caso}: {body}"
                        );
                    }
                }
            }
        }
    }
}
