//! Propiedades de la puerta de las consultas automáticas de versión nueva
//! (#18): con versión de paquete se programan siempre, sea cual sea el tipo de
//! paquete (también `Unpackaged`: Windows, macOS y el tar.gz avisan); sin ella
//! (compilación propia) nunca. Se prueba `Backend::programar_consultas`, que
//! decide y programa; `schedule_update_checks` solo la llama con
//! `PACKAGE_VERSION` y `Package::detect()`. Sin cubrir: ese cableado (una
//! condición añadida en `schedule_update_checks`, fuera de
//! `programar_consultas`, no la atrapa este test) y la espera de 20 s con su
//! bucle, que no se esperan: el runtime se descarta al acabar.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use lcore::update::Package;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::backend::Backend;

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Un backend real (núcleo en una carpeta temporal, sin red) que dura todo el
/// proceso de pruebas; las tareas que programa duermen 20 s y no llegan a correr.
fn backend() -> &'static Backend {
    static B: OnceLock<(Backend, tokio::runtime::Runtime, tempfile::TempDir)> = OnceLock::new();
    &B.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let core = rt
            .block_on(Core::open(Options {
                data_dir: Some(dir.path().to_path_buf()),
                offline: true,
                secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            }))
            .unwrap();
        (Backend::new(core, rt.handle().clone()), rt, dir)
    })
    .0
}

/// Los siete paquetes, con rutas de AppImage variadas.
fn paquete() -> impl Strategy<Value = Package> {
    prop_oneof![
        "\\PC{0,24}".prop_map(|p| Package::AppImage {
            path: PathBuf::from(p)
        }),
        Just(Package::Flatpak),
        Just(Package::Arch),
        Just(Package::WindowsInstaller),
        Just(Package::Archive),
        Just(Package::MacApp),
        Just(Package::Unpackaged),
    ]
}

/// Versión de paquete no vacía: semver con sufijo de revisión (`0.1.0.r23`),
/// con prerelease o metadatos de build (`0.2.0-beta.1`, `1.0.0+abc`), texto
/// ASCII imprimible con cualquier signo, o cualquier texto con al menos un
/// carácter (espacios incluidos).
fn version() -> impl Strategy<Value = String> {
    prop_oneof![
        (
            0u32..100,
            0u32..100,
            0u32..1000,
            proptest::option::of(0u32..1000)
        )
            .prop_map(|(a, b, c, r)| match r {
                Some(r) => format!("{a}.{b}.{c}.r{r}"),
                None => format!("{a}.{b}.{c}"),
            }),
        "[0-9]{1,3}(\\.[0-9]{1,3}){0,3}(-[0-9A-Za-z.]{1,8})?(\\+[0-9A-Za-z.]{1,8})?",
        "[ -~]{1,16}",
        "\\PC{1,16}",
        Just(" ".to_string()),
        Just("0".to_string()),
    ]
}

proptest! {
    #![proptest_config(config(128))]

    /// Con versión de paquete se programan, sea cual sea el paquete.
    #[test]
    fn con_version_de_paquete_siempre_busca(v in version(), p in paquete()) {
        prop_assert!(backend().programar_consultas(&v, &p), "{v:?} {p:?}");
    }

    /// Sin versión de paquete (compilación propia) nunca programa.
    #[test]
    fn sin_version_de_paquete_nunca_busca(p in paquete()) {
        prop_assert!(!backend().programar_consultas("", &p), "{p:?}");
    }
}
