//! El aviso de versión nueva solo propaga enlaces `https://` del manifiesto,
//! sea cual sea el paquete que pregunta (`latest.json` no va firmado como
//! conjunto y sus enlaces acaban en el navegador del sistema).

use std::sync::Arc;

use lcore::secrets::MemoryStore;
use lcore::update::{DOWNLOAD_PAGE, MANIFEST_URL_ENV, Package};
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Semilla fija y sin persistencia, como `proptest_util::config` del núcleo.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

fn enlace() -> impl Strategy<Value = String> {
    let comienzo = prop::sample::select(
        &[
            "https://",
            "https://",
            "HTTPS://",
            " https://",
            "\thttps://",
            "https:/",
            "http://",
            "file:///C:/Windows/System32/calc.exe#",
            "ms-msdt:",
            "javascript:",
            "//",
            "",
        ][..],
    );
    prop_oneof![
        (comienzo, "[a-z0-9./:?=&%#@_-]{0,24}").prop_map(|(a, b)| format!("{a}{b}")),
        "\\PC{0,24}",
    ]
}

fn paquete() -> impl Strategy<Value = Package> {
    prop::sample::select(vec![
        Package::AppImage {
            path: "/x/Shard.AppImage".into(),
        },
        Package::Flatpak,
        Package::Arch,
        Package::WindowsInstaller,
        Package::Archive,
        Package::MacApp,
        Package::Unpackaged,
    ])
}

/// La clave que `tools/shard-release` escribe en el manifiesto para este
/// paquete en el sistema donde corre la prueba, calculada aquí a mano y no con
/// `artifact_key`, para que una clave equivocada no pase desapercibida.
fn clave_del_manifiesto(package: &Package) -> Option<String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let tipo = match package {
        Package::AppImage { .. } => "appimage",
        Package::Flatpak => "flatpak",
        Package::Arch => "arch",
        Package::WindowsInstaller => "nsis",
        Package::Archive if os == "windows" => "zip",
        Package::Archive => "tar",
        Package::MacApp => return Some("macos-universal-dmg".to_owned()),
        Package::Unpackaged => return None,
    };
    Some(format!("{os}-{arch}-{tipo}"))
}

proptest! {
    #![proptest_config(config(48))]

    /// Con el enlace de descarga y el de las notas que ponga el manifiesto, lo
    /// que sale de `check_update` es ese enlace si empieza por `https://` y, si
    /// no, la página de descargas (descarga) o nada (notas).
    #[test]
    fn solo_https_llega_al_aviso(url in enlace(), notes in prop::option::of(enlace()), package in paquete()) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let server = MockServer::start().await;
            let tmp = tempfile::tempdir().unwrap();
            let core = Core::open(Options {
                data_dir: Some(tmp.path().join("datos")),
                secrets: Some(Arc::new(MemoryStore::default())),
                ..Options::default()
            })
            .await
            .unwrap();
            let mut files = serde_json::Map::new();
            if let Some(clave) = clave_del_manifiesto(&package) {
                files.insert(
                    clave,
                    serde_json::json!({"url": url, "size": 1, "sha256": "00", "signature": "x"}),
                );
            }
            let manifest = serde_json::json!({
                "schema": 1, "version": "0.2.0", "notes_url": notes, "files": files
            });
            Mock::given(method("GET"))
                .and(path("/latest.json"))
                .respond_with(ResponseTemplate::new(200).set_body_json(&manifest))
                .mount(&server)
                .await;
            // SAFETY: solo esta prueba toca la variable en este proceso.
            unsafe { std::env::set_var(MANIFEST_URL_ENV, format!("{}/latest.json", server.uri())) };

            let info = core.check_update("0.1.0", &package).await.unwrap().unwrap();
            let esperado = match package {
                Package::Unpackaged => DOWNLOAD_PAGE,
                _ if url.starts_with("https://") => url.as_str(),
                _ => DOWNLOAD_PAGE,
            };
            prop_assert_eq!(info.download_url(), esperado);
            let notas = notes.as_deref().filter(|n| n.starts_with("https://"));
            prop_assert_eq!(info.notes_url.as_deref(), notas);
            Ok(())
        })?;
    }
}
