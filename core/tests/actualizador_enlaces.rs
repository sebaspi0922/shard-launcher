//! The new-version notice only propagates `https://` links from the manifest, whatever
//! package asks (`latest.json` is not signed as a whole and its links end up in the
//! system browser).

use std::sync::Arc;

use lcore::secrets::MemoryStore;
use lcore::update::{DOWNLOAD_PAGE, MANIFEST_URL_ENV, Package};
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Fixed seed and no persistence, like `proptest_util::config` of the core.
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
        Package::Deb,
        Package::WindowsInstaller,
        Package::Archive,
        Package::MacApp,
        Package::Unpackaged,
    ])
}

/// The key that `tools/shard-release` writes in the manifest for this package on the
/// system where the test runs, computed here by hand and not with `artifact_key`, so a
/// wrong key does not go unnoticed.
fn clave_del_manifiesto(package: &Package) -> Option<String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let tipo = match package {
        Package::AppImage { .. } => "appimage",
        Package::Flatpak => "flatpak",
        Package::Arch => "arch",
        Package::Deb => "deb",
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

    /// With the download link and the notes link that the manifest puts, what comes out of
    /// `check_update` is that link if it starts with `https://` and, if not, the downloads
    /// page (download) or nothing (notes).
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
            // `check_update` offers nothing that does not exceed this program's own version, so
            // the manifest announces one that the workspace never reaches.
            let manifest = serde_json::json!({
                "schema": 1, "version": "9999.0.0", "notes_url": notes, "files": files
            });
            Mock::given(method("GET"))
                .and(path("/latest.json"))
                .respond_with(ResponseTemplate::new(200).set_body_json(&manifest))
                .mount(&server)
                .await;
            // SAFETY: only this test touches the variable in this process.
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
