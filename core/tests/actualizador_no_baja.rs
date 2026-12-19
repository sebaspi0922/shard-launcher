//! El aviso de versión nueva solo sale si la del manifiesto es estrictamente
//! mayor que la instalada y que la de este programa, sea cual sea la forma en que ambas se escriban, y
//! una versión que no se entiende (pre-release mal formada, partes de más) se
//! rechaza en vez de tomarse por otra. El manifiesto no va firmado: este es el freno
//! ante un `latest.json` viejo o ajeno.

use std::sync::Arc;

use lcore::secrets::MemoryStore;
use lcore::update::{MANIFEST_URL_ENV, Package};
use lcore::{Core, Error, Options};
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

/// La versión de este programa como (mayor, menor, parche, revisión) y si
/// es una pre-release (`0.2.0-beta.1`, que va justo antes de la `0.2.0`).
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

/// Una estable supera a la de este programa si es mayor o, siendo la
/// propia una pre-release, si es su misma estable.
fn supera_a_la_propia(v: [u64; 4]) -> bool {
    match propia() {
        (p, true) => v >= p,
        (p, false) => v > p,
    }
}

/// (mayor, menor, parche, revisión), pequeños para que choquen. El mayor
/// parte del de este programa para que también salgan versiones por encima.
fn numeros() -> impl Strategy<Value = [u64; 4]> {
    prop::array::uniform4(prop_oneof![0u64..3, 0u64..12]).prop_map(|mut v| {
        v[0] += propia().0[0];
        v
    })
}

/// La versión escrita como la puede traer el manifiesto o la app.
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

/// Sirve `version` como la del manifiesto y apunta la app a él.
async fn manifiesto(server: &MockServer, version: &str) {
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/latest.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "schema": 1, "version": version, "files": {}
        })))
        .mount(server)
        .await;
    // SAFETY: solo esta prueba toca la variable en este proceso (las pruebas
    // de este archivo comparten manifiesto y corren una detrás de otra por
    // el cerrojo de abajo).
    unsafe { std::env::set_var(MANIFEST_URL_ENV, format!("{}/latest.json", server.uri())) };
}

/// Las pruebas de este archivo comparten la variable de entorno.
static CERROJO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

proptest! {
    #![proptest_config(config(64))]

    /// `check_update` da aviso si y solo si la versión del manifiesto es
    /// mayor que la actual y que la de este programa (`current` viene de
    /// fuera y no puede bajar el listón), comparando (mayor, menor, parche, revisión) y no
    /// el texto: `0.10.0` es mayor que `0.9.0`, `0.1.0.r9` que `0.1.0` y un
    /// `v` o un `+meta` no cuentan.
    #[test]
    fn avisa_si_y_solo_si_la_del_manifiesto_es_mayor(
        nueva in numeros(),
        otra in numeros(),
        // 0: sin relación; 1: la misma; 2: un número distinto en una posición.
        modo in 0u8..3,
        pos in 0usize..4,
        sube in any::<bool>(),
        (rev_n, rev_a, uve_n, uve_a) in (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()),
        meta in prop::option::of("[a-z0-9]{0,4}"),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // Dos de cada tres casos pegados a la versión nueva: salen la
            // igualdad y los vecinos, que son los bordes.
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

/// Una versión del manifiesto que no se entiende no da aviso ni se toma por
/// la de antes: se rechaza con un error.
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

/// Con el manifiesto igual o más viejo que lo instalado, nada que avisar,
/// aunque lo instalado sea una compilación con revisión o el manifiesto traiga
/// una pre-release de lo instalado.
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
        // Con mayor 9, por encima de la versión propia: solo los salva el orden de la pre-release.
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
    // Una versión instalada que no se entiende tampoco se toma por otra.
    manifiesto(&server, "9.9.9").await;
    for rara in ["0.1.4-", "0.1.4-beta..1", "dev", ""] {
        match core.check_update(rara, &Package::Unpackaged).await {
            Err(Error::InvalidInput(_)) => {}
            otro => panic!("{rara:?}: se esperaba error: {otro:?}"),
        }
    }
}
