//! Sin certificados del sistema: las órdenes sin red funcionan y las de red
//! dicen qué pasa. `SSL_CERT_FILE`/`SSL_CERT_DIR` apuntando a nada hacen que
//! rustls-platform-verifier no cargue ningún certificado (solo Linux).
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Command, Output};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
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
    assert!(
        stderr.contains("error: no se pudieron cargar los certificados"),
        "{stderr}"
    );
    assert!(stderr.contains("detalle: "), "{stderr}");
}

/// De dónde salen (o no) los certificados: ninguno de los tres carga uno.
#[derive(Debug, Clone, Copy)]
enum Certs {
    /// `SSL_CERT_FILE` y `SSL_CERT_DIR` a rutas que no existen.
    Nada,
    /// `SSL_CERT_FILE` a un archivo con basura.
    Basura,
    /// `SSL_CERT_DIR` a una carpeta vacía.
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

proptest! {
    #![proptest_config(Config {
        cases: 12,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    })]

    /// Sin ningún certificado cargado (de la forma que sea), lo que no usa la
    /// red sale bien y de lo que sí la usa solo falla la petición: con
    /// `no_ca_certs`, y con `--offline` es «sin conexión», no un error de red.
    #[test]
    fn sin_certificados_solo_falla_la_peticion_real(
        certs in prop::sample::select(&[Certs::Nada, Certs::Basura, Certs::Vacio][..]),
        orden in prop::sample::select(&[
            Orden::Paths,
            Orden::InstanciasSinRed,
            Orden::InstanciasConRedPermitida,
            Orden::VersionesSinRed,
            Orden::VersionesConRed,
        ][..]),
    ) {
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
                prop_assert_eq!(out.status.code(), Some(0), "{}", stderr);
            }
            Orden::VersionesSinRed | Orden::VersionesConRed => {
                let body: Value = serde_json::from_slice(&out.stdout).expect("JSON de error");
                let (error, causa) = match orden {
                    Orden::VersionesSinRed => ("offline", Value::Null),
                    _ => ("network", Value::from("no_ca_certs")),
                };
                prop_assert_eq!(&body["error"], error, "{}", body);
                prop_assert_eq!(&body["cause"], &causa, "{}", body);
                prop_assert_eq!(out.status.code(), Some(5));
            }
        }
    }
}
