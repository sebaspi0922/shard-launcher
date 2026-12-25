//! The `latest.json` written by `shard-release` is read with the app's parser
//! (`lcore::update::Manifest`) and its signatures pass the verification of
//! `lcore::update::verify_artifact`, the same one `install_update` uses.

use std::path::Path;

use lcore::Error;
use lcore::update::{Manifest, Package, verify_artifact};
use shard_release::{Release, build, generate_keypair, read_public_key, read_secret_key};

const VERSION: &str = "0.1.1";
const BASE: &str = "https://github.com/sebaspi0922/shard-launcher/releases/download/v0.1.1";
const FILES: &[&str] = &[
    "Shard-0.1.1-linux-x86_64.AppImage",
    "Shard-0.1.1-linux-x86_64.deb",
    "Shard-0.1.1-linux-x86_64.rpm",
    "Shard-0.1.1-linux-x86_64.tar.gz",
    "Shard-0.1.1-macos-universal.dmg",
    "Shard-0.1.1-windows-x86_64-setup.exe",
    "Shard-0.1.1-windows-x86_64.zip",
];

fn release(dir: &Path) -> Release<'_> {
    Release {
        dir,
        version: VERSION,
        base_url: BASE,
        pub_date: "2026-11-28T12:00:00Z",
        notes: Some("Beta".into()),
        notes_url: Some("https://github.com/sebaspi0922/shard-launcher/releases/tag/v0.1.1".into()),
    }
}

/// (private key, public key in base64, folder with the packages)
fn setup() -> (String, String, tempfile::TempDir) {
    let (sk, pk) = generate_keypair().unwrap();
    let dir = tempfile::tempdir().unwrap();
    for name in FILES {
        std::fs::write(dir.path().join(name), format!("contenido de {name}")).unwrap();
    }
    std::fs::write(dir.path().join("SHA256SUMS.txt"), "no es un paquete").unwrap();
    (sk, pk, dir)
}

fn rejected(r: lcore::Result<()>) -> bool {
    matches!(r, Err(Error::UpdateRejected(_)))
}

#[test]
fn la_app_lee_el_manifiesto_y_acepta_las_firmas() {
    let (sk, pk, dir) = setup();
    let pk_b64 = pk.lines().last().unwrap().trim().to_owned();
    build(
        &release(dir.path()),
        &read_secret_key(&sk).unwrap(),
        &read_public_key(&pk).unwrap(),
    )
    .unwrap();

    let text = std::fs::read_to_string(dir.path().join("latest.json")).unwrap();
    let m: Manifest = serde_json::from_str(&text).unwrap();
    assert_eq!(m.schema, lcore::update::MANIFEST_SCHEMA);
    assert_eq!(m.version, VERSION);
    assert_eq!(m.notes.as_deref(), Some("Beta"));
    assert_eq!(m.files.len(), FILES.len());

    // The key the AppImage looks for on Linux x86_64 is there.
    let appimage_key = "linux-x86_64-appimage";
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert_eq!(
            Package::AppImage { path: "/x".into() }
                .artifact_key()
                .unwrap(),
            appimage_key
        );
    }
    // Each of the other installations finds its package in the manifest.
    for (package, os, arch, file) in [
        (
            Package::WindowsInstaller,
            "windows",
            "x86_64",
            "Shard-0.1.1-windows-x86_64-setup.exe",
        ),
        (
            Package::Archive,
            "windows",
            "x86_64",
            "Shard-0.1.1-windows-x86_64.zip",
        ),
        (
            Package::Archive,
            "linux",
            "x86_64",
            "Shard-0.1.1-linux-x86_64.tar.gz",
        ),
        (
            Package::Deb,
            "linux",
            "x86_64",
            "Shard-0.1.1-linux-x86_64.deb",
        ),
        (
            Package::Rpm,
            "linux",
            "x86_64",
            "Shard-0.1.1-linux-x86_64.rpm",
        ),
        (
            Package::MacApp,
            "macos",
            "aarch64",
            "Shard-0.1.1-macos-universal.dmg",
        ),
        (
            Package::MacApp,
            "macos",
            "x86_64",
            "Shard-0.1.1-macos-universal.dmg",
        ),
    ] {
        let key = package.artifact_key_for(os, arch).unwrap();
        assert_eq!(
            m.files[&key].url,
            format!("{BASE}/{file}"),
            "{package:?} {os} {arch}"
        );
    }
    let a = &m.files[appimage_key];
    assert_eq!(a.url, format!("{BASE}/Shard-0.1.1-linux-x86_64.AppImage"));

    for (key, a) in &m.files {
        let name = a.url.rsplit('/').next().unwrap();
        let path = dir.path().join(name);
        let data = std::fs::read(&path).unwrap();
        assert_eq!(a.size, data.len() as u64, "{key}");
        {
            use sha2::Digest;
            assert_eq!(a.sha256, hex::encode(sha2::Sha256::digest(&data)), "{key}");
        }
        // The standalone .minisig is the same signature as the manifest's.
        let loose = std::fs::read_to_string(format!("{}.minisig", path.display())).unwrap();
        assert_eq!(loose, a.signature, "{key}");
        verify_artifact(&path, &a.signature, &m.version, key, &pk_b64).unwrap();
        // A signature is not valid for another package or another version.
        assert!(rejected(verify_artifact(
            &path,
            &a.signature,
            &m.version,
            "linux-x86_64-otro",
            &pk_b64
        )));
        assert!(rejected(verify_artifact(
            &path,
            &a.signature,
            "0.1.2",
            key,
            &pk_b64
        )));
    }
}

#[test]
fn rechaza_un_archivo_o_una_firma_alterados() {
    let (sk, pk, dir) = setup();
    let pk_b64 = pk.lines().last().unwrap().trim().to_owned();
    let m = build(
        &release(dir.path()),
        &read_secret_key(&sk).unwrap(),
        &read_public_key(&pk).unwrap(),
    )
    .unwrap();
    let key = "linux-x86_64-appimage";
    let sig = &m.files[key].signature;
    let path = dir.path().join("Shard-0.1.1-linux-x86_64.AppImage");

    // Signature with one byte changed in the file's signature line.
    let mut lines: Vec<String> = sig.lines().map(str::to_owned).collect();
    let mut bytes = lines[1].clone().into_bytes();
    bytes[10] = if bytes[10] == b'A' { b'B' } else { b'A' };
    lines[1] = String::from_utf8(bytes).unwrap();
    let tampered = lines.join("\n") + "\n";
    assert!(rejected(verify_artifact(
        &path, &tampered, VERSION, key, &pk_b64
    )));

    // File changed after signing.
    std::fs::write(&path, "otro contenido").unwrap();
    assert!(rejected(verify_artifact(&path, sig, VERSION, key, &pk_b64)));

    // Public key from another pair.
    let (_, other) = generate_keypair().unwrap();
    let other = other.lines().last().unwrap().trim().to_owned();
    std::fs::write(&path, "contenido de Shard-0.1.1-linux-x86_64.AppImage").unwrap();
    verify_artifact(&path, sig, VERSION, key, &pk_b64).unwrap();
    assert!(rejected(verify_artifact(&path, sig, VERSION, key, &other)));
}

#[test]
fn no_firma_con_una_clave_que_no_es_la_publica() {
    let (sk, _, dir) = setup();
    let (_, other_pk) = generate_keypair().unwrap();
    assert!(
        build(
            &release(dir.path()),
            &read_secret_key(&sk).unwrap(),
            &read_public_key(&other_pk).unwrap()
        )
        .is_err()
    );
}

#[test]
fn rechaza_paquetes_desconocidos_y_exige_el_appimage() {
    let (sk, pk, dir) = setup();
    let (sk, pk) = (read_secret_key(&sk).unwrap(), read_public_key(&pk).unwrap());
    std::fs::write(dir.path().join("Shard-0.1.1-linux-x86_64.flatpak"), "x").unwrap();
    assert!(
        build(&release(dir.path()), &sk, &pk)
            .unwrap_err()
            .contains("unknown")
    );
    std::fs::remove_file(dir.path().join("Shard-0.1.1-linux-x86_64.flatpak")).unwrap();
    std::fs::remove_file(dir.path().join("Shard-0.1.1-linux-x86_64.AppImage")).unwrap();
    assert!(
        build(&release(dir.path()), &sk, &pk)
            .unwrap_err()
            .contains("AppImage")
    );
}
