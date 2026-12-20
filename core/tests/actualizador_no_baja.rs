//! The new-version notice only appears if the manifest's version is strictly higher
//! than the installed one and than this program's, however both are written, and a
//! version that is not understood (malformed pre-release, extra parts) is rejected
//! instead of being mistaken for another. The manifest is not signed: this is the brake
//! against an old or foreign `latest.json`.

use std::sync::Arc;

use lcore::secrets::MemoryStore;
use lcore::update::{MANIFEST_URL_ENV, Package};
use lcore::{Core, Error, Options};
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

/// The version of this program as (major, minor, patch, revision) and whether it is a
/// pre-release (`0.2.0-beta.1`, which goes right before `0.2.0`).
fn propia() -> ([u64; 4], bool) {
    let (numeros, pre) = match env!("CARGO_PKG_VERSION").split_once('-') {
        Some((n, _)) => (n, true),
        None => (env!("CARGO_PKG_VERSION"), false),
    };
    let mut out = [0; 4];
    for (slot, n) in out.iter_mut().zip(numeros.split('.')) {
        *slot = n.trim_start_matches('r').parse().unwrap();
    }
    (out, pre)
}

/// A stable version exceeds this program's if it is higher or, if the own one is a
/// pre-release, if it is its own stable.
fn supera_a_la_propia(v: [u64; 4]) -> bool {
    match propia() {
        (p, true) => v >= p,
        (p, false) => v > p,
    }
}

/// (major, minor, patch, revision), small so they collide. The major starts from this
/// program's so that versions above it also come out.
fn numeros() -> impl Strategy<Value = [u64; 4]> {
    prop::array::uniform4(prop_oneof![0u64..3, 0u64..12]).prop_map(|mut v| {
        v[0] += propia().0[0];
        v
    })
}

/// The version written as the manifest or the app may carry it.
fn escrita([a, b, c, r]: [u64; 4], con_revision: bool, uve: bool, meta: Option<&str>) -> String {
    let mut s = format!("{}{a}.{b}.{c}", if uve { "v" } else { "" });
    if con_revision || r != 0 {
        s.push_str(&format!(".r{r}"));
    }
    if let Some(m) = meta {
        s.push('+');
        s.push_str(m);
    }
    s
}

async fn core(dir: &std::path::Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.join("datos")),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Serves `version` as the manifest's and points the app at it.
async fn manifiesto(server: &MockServer, version: &str) {
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "schema": 1, "version": version, "files": {}
        })))
        .mount(server)
        .await;
    // SAFETY: only this test touches the variable in this process (the tests in this file
    // share the manifest and run one after another through the lock below).
    unsafe { std::env::set_var(MANIFEST_URL_ENV, format!("{}/latest.json", server.uri())) };
}

/// The tests in this file share the environment variable.
static CERROJO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

proptest! {
    #![proptest_config(config(64))]

    /// `check_update` gives a notice if and only if the manifest's version is higher than
    /// the current one and than this program's (`current` comes from outside and cannot
    /// lower the bar), comparing (major, minor, patch, revision) and not the text: `0.10.0`
    /// is higher than `0.9.0`, `0.1.0.r9` than `0.1.0` and a `v` or a `+meta` do not count.
    #[test]
    fn avisa_si_y_solo_si_la_del_manifiesto_es_mayor(
        nueva in numeros(),
        otra in numeros(),
        // 0: unrelated; 1: the same; 2: a different number in one position.
        modo in 0u8..3,
        pos in 0usize..4,
        sube in any::<bool>(),
        (rev_n, rev_a, uve_n, uve_a) in (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()),
        meta in prop::option::of("[a-z0-9]{0,4}"),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // Two of every three cases close to the new version: equality and the neighbors come
            // out, which are the edges.
            let mut actual = otra;
            match modo {
                1 => actual = nueva,
                2 => {
                    actual = nueva;
                    actual[pos] = if sube || actual[pos] == 0 {
                        actual[pos] + 1
                    } else {
                        actual[pos] - 1
                    };
                }
                _ => {}
            }
            let _g = CERROJO.lock().await;
            let server = MockServer::start().await;
            let tmp = tempfile::tempdir().unwrap();
            let core = core(tmp.path()).await;
            let del_manifiesto = escrita(nueva, rev_n, uve_n, meta.as_deref());
            let instalada = escrita(actual, rev_a, uve_a, None);
            manifiesto(&server, &del_manifiesto).await;

            let info = core
                .check_update(&instalada, &Package::Unpackaged)
                .await
                .unwrap();
            prop_assert_eq!(
                info.is_some(),
                nueva > actual && supera_a_la_propia(nueva),
                "manifiesto {:?}, instalada {:?}",
                del_manifiesto,
                instalada
            );
            if let Some(i) = info {
                prop_assert_eq!(i.version, del_manifiesto);
                prop_assert_eq!(i.current, instalada);
            }
            Ok(())
        })?;
    }
}

/// A manifest version that is not understood gives no notice and is not mistaken for
/// the earlier one: it is rejected with an error.
#[tokio::test]
async fn una_version_que_no_se_entiende_se_rechaza() {
    let _g = CERROJO.lock().await;
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let core = core(tmp.path()).await;
    for rara in [
        "0.2.0-",
        "0.2.0-beta..1",
        "0.2.0-beta.01",
        "0.2.0.r1-beta",
        "0.2",
        "0.2.0.1",
        "0.2.0.r1.r2",
        "latest",
        "",
        "99999999999999999999.0.0",
    ] {
        manifiesto(&server, rara).await;
        match core.check_update("0.1.0", &Package::Unpackaged).await {
            Err(Error::UpdateRejected(_)) => {}
            otro => panic!("{rara:?}: se esperaba rechazo: {otro:?}"),
        }
    }
}

/// With the manifest equal to or older than what is installed, nothing to notify, even
/// if what is installed is a build with a revision or the manifest carries a
/// pre-release of what is installed.
#[tokio::test]
async fn un_manifiesto_viejo_no_avisa() {
    let _g = CERROJO.lock().await;
    let server = MockServer::start().await;
    let tmp = tempfile::tempdir().unwrap();
    let core = core(tmp.path()).await;
    for (manifiesto_v, instalada) in [
        ("0.1.4", "0.1.4"),
        ("0.1.4", "0.1.4.r23"),
        ("0.1.3", "0.1.4"),
        ("0.9.0", "0.10.0"),
        ("v0.1.4+x", "0.1.4"),
        ("0.0.1", "1.0.0"),
        // With major 9, above the own version: only the pre-release order saves them.
        ("9.1.4-beta", "9.1.4"),
        ("9.1.4-beta.9", "9.1.4-beta.10"),
        ("9.1.4-beta.2", "9.1.4-rc.1"),
        ("9.1.4-rc.1", "9.1.4"),
    ] {
        manifiesto(&server, manifiesto_v).await;
        let info = core
            .check_update(instalada, &Package::Unpackaged)
            .await
            .unwrap();
        assert!(
            info.is_none(),
            "{manifiesto_v} contra {instalada}: {info:?}"
        );
    }
    // An installed version that is not understood is not mistaken for another either.
    manifiesto(&server, "9.9.9").await;
    for rara in ["0.1.4-", "0.1.4-beta..1", "dev", ""] {
        match core.check_update(rara, &Package::Unpackaged).await {
            Err(Error::InvalidInput(_)) => {}
            otro => panic!("{rara:?}: se esperaba error: {otro:?}"),
        }
    }
}
