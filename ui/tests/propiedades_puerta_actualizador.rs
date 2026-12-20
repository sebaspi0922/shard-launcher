//! Properties of the gate for automatic new-version checks (#18): with a package version
//! they are always scheduled, whatever the package type (also `Unpackaged`: Windows, macOS
//! and the tar.gz notify); without it (own build) never. `Backend::programar_consultas` is
//! tested, which decides and schedules; `schedule_update_checks` only calls it with
//! `PACKAGE_VERSION` and `Package::detect()`. Not covered: that wiring (a condition added in
//! `schedule_update_checks`, outside `programar_consultas`, is not caught by this test) and
//! the 20 s wait with its loop, which are not waited for: the runtime is dropped at the end.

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

/// A real backend (core in a temporary folder, no network) that lasts the whole test
/// process; the tasks it schedules sleep 20 s and never get to run.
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

/// The seven packages, with varied AppImage paths.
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

/// Non-empty package version: semver with a revision suffix (`0.1.0.r23`), with prerelease
/// or build metadata (`0.2.0-beta.1`, `1.0.0+abc`), printable ASCII text with any sign, or
/// any text with at least one character (spaces included).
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

    /// With a package version they are scheduled, whatever the package.
    #[test]
    fn con_version_de_paquete_siempre_busca(v in version(), p in paquete()) {
        prop_assert!(backend().programar_consultas(&v, &p), "{v:?} {p:?}");
    }

    /// Without a package version (own build) it never schedules.
    #[test]
    fn sin_version_de_paquete_nunca_busca(p in paquete()) {
        prop_assert!(!backend().programar_consultas("", &p), "{p:?}");
    }
}
