//! Properties of `vanilla_version` without a network or with a broken network: in
//! offline mode nothing is requested, without a connection the local JSON is valid
//! and a bad response never replaces the local JSON. The space is finite
//! (2 x 2 x 3 x 5 = 60 combinations), so it is walked entirely: coverage does not
//! depend on a seed.

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::testutil::{core_un_intento, sha1_hex};

const ID: &str = "1.21.1";

/// What the Mojang server does with the request for the version JSON.
#[derive(Debug, Clone, Copy)]
enum Servidor {
    /// 200 with the new JSON, which matches the SHA-1 of the manifest.
    Bueno,
    /// 200 with a body that does not match the SHA-1 of the manifest.
    CuerpoMalo,
    NoEncontrado,
    Error500,
    /// Nobody listens on the port: connection error.
    Caido,
}

/// Which SHA-1 the cached manifest carries for this version.
#[derive(Debug, Clone, Copy)]
enum Sha1 {
    Ausente,
    /// The one of the local JSON (only makes sense if there is a local JSON).
    Igual,
    /// Another: the one of the new JSON, or any one if the server answers badly.
    Distinto,
}

fn json_bytes(main_class: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"id": ID, "mainClass": main_class})).unwrap()
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A loopback port that accepts the connection and closes it without answering: the
/// request fails with a network error (without depending on the system rejecting a
/// connection to a closed port quickly, or on nobody else taking the port).
async fn url_caida() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((conexion, _)) = l.accept().await {
            drop(conexion);
        }
    });
    format!("http://127.0.0.1:{port}/{ID}.json")
}

const SERVIDORES: [Servidor; 5] = [
    Servidor::Bueno,
    Servidor::CuerpoMalo,
    Servidor::NoEncontrado,
    Servidor::Error500,
    Servidor::Caido,
];

const SHA1S: [Sha1; 3] = [Sha1::Ausente, Sha1::Igual, Sha1::Distinto];

/// For every combination of mode (offline or not), local JSON (absent or present),
/// cached manifest SHA-1 and server response:
///
/// - offline: the network receives 0 requests and the local JSON comes out, or
///   `Offline` if there is none;
/// - with an up-to-date local JSON (same SHA-1 or no SHA-1): nothing is downloaded;
/// - outdated: the good one is downloaded and saved; without a connection the local
///   one is valid; a 404/500 or a body with another SHA-1 is an error and the local
///   JSON stays intact (a bad response is never used or saved).
#[test]
fn vanilla_version_sin_red_o_con_red_rota() {
    let rt = rt();
    let mut casos = 0;
    for offline in [false, true] {
        for hay_local in [false, true] {
            for sha1 in SHA1S {
                for servidor in SERVIDORES {
                    rt.block_on(caso(offline, hay_local, sha1, servidor));
                    casos += 1;
                }
            }
        }
    }
    assert_eq!(casos, 60);
}

async fn caso(offline: bool, hay_local: bool, sha1: Sha1, servidor: Servidor) {
    let clase = "x";
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), offline).await;
    let local_raw = json_bytes(&format!("local-{clase}"));
    let nuevo_raw = json_bytes(&format!("nuevo-{clase}"));
    if hay_local {
        core.save_version_json(&local_raw).await.unwrap();
    }

    // What the server serves when it answers 200, and the SHA-1 that the manifest
    // declares (`otra cosa` matches neither of the two JSONs).
    let servido = match servidor {
        Servidor::CuerpoMalo => json_bytes(&format!("malo-{clase}")),
        _ => nuevo_raw.clone(),
    };
    let sha1_manifiesto: Option<String> = match sha1 {
        Sha1::Ausente => None,
        Sha1::Igual if hay_local => Some(sha1_hex(&local_raw)),
        Sha1::Igual => Some(sha1_hex(b"otra cosa")),
        Sha1::Distinto if matches!(servidor, Servidor::CuerpoMalo) => Some(sha1_hex(b"otra cosa")),
        Sha1::Distinto => Some(sha1_hex(&nuevo_raw)),
    };
    let server = MockServer::start().await;
    let respuesta = match servidor {
        Servidor::Bueno | Servidor::CuerpoMalo | Servidor::Caido => {
            ResponseTemplate::new(200).set_body_bytes(servido.clone())
        }
        Servidor::NoEncontrado => ResponseTemplate::new(404),
        Servidor::Error500 => ResponseTemplate::new(500),
    };
    Mock::given(method("GET"))
        .and(path(format!("/{ID}.json")))
        .respond_with(respuesta)
        .mount(&server)
        .await;
    let url = match servidor {
        Servidor::Caido => url_caida().await,
        _ => format!("{}/{ID}.json", server.uri()),
    };
    let versiones: Vec<Value> =
        vec![json!({"id": ID, "type": "release", "url": url, "sha1": sha1_manifiesto})];
    let manifiesto = json!({"latest": {"release": ID, "snapshot": ID}, "versions": versiones});
    core.http()
        .seed_cache(MANIFEST_URL, &manifiesto.to_string())
        .await;

    let res = core.vanilla_version(ID).await;
    let pedidas = server.received_requests().await.unwrap().len();
    let en_disco = core.installed_version_json(ID).await.unwrap();
    let clase_en_disco = en_disco.as_ref().and_then(|i| i.main_class.clone());
    let ctx = format!("offline={offline} local={hay_local} {sha1:?} {servidor:?}");

    let al_dia = hay_local && matches!(sha1, Sha1::Ausente | Sha1::Igual);
    if offline {
        assert_eq!(pedidas, 0, "offline pidió a la red: {ctx}");
        if hay_local {
            assert_eq!(
                res.unwrap().main_class,
                Some(format!("local-{clase}")),
                "{ctx}"
            );
        } else {
            assert!(matches!(res, Err(Error::Offline { .. })), "{ctx}: {res:?}");
        }
        assert_eq!(clase_en_disco.is_some(), hay_local, "{ctx}");
    } else if al_dia {
        assert_eq!(pedidas, 0, "{ctx}");
        assert_eq!(
            res.unwrap().main_class,
            Some(format!("local-{clase}")),
            "{ctx}"
        );
    } else {
        let local = hay_local.then(|| format!("local-{clase}"));
        match servidor {
            // It answers 200: valid if there is no SHA-1 or it matches the body.
            Servidor::Bueno | Servidor::CuerpoMalo => {
                assert_eq!(pedidas, 1, "{ctx}");
                let coincide = sha1_manifiesto
                    .as_ref()
                    .is_none_or(|h| *h == sha1_hex(&servido));
                if coincide {
                    let clase_servida = if matches!(servidor, Servidor::Bueno) {
                        "nuevo"
                    } else {
                        "malo"
                    };
                    let esperada = Some(format!("{clase_servida}-{clase}"));
                    assert_eq!(res.unwrap().main_class, esperada.clone(), "{ctx}");
                    assert_eq!(clase_en_disco, esperada, "{ctx}");
                } else {
                    assert!(
                        matches!(res, Err(Error::HashMismatch { .. })),
                        "{ctx}: {res:?}"
                    );
                    assert_eq!(clase_en_disco, local, "{ctx}");
                }
            }
            // Without a connection the local one is valid, even if it is outdated.
            Servidor::Caido if hay_local => {
                assert_eq!(res.unwrap().main_class, local.clone(), "{ctx}");
                assert_eq!(clase_en_disco, local, "{ctx}");
            }
            Servidor::Caido => {
                assert!(matches!(res, Err(Error::Network(_))), "{ctx}: {res:?}");
                assert!(clase_en_disco.is_none(), "{ctx}");
            }
            Servidor::NoEncontrado | Servidor::Error500 => {
                assert!(
                    matches!(res, Err(Error::HttpStatus { .. })),
                    "{ctx}: {res:?}"
                );
                assert_eq!(clase_en_disco, local, "{ctx}");
            }
        }
    }
}

/// A cut version JSON (a damaged disk, a copy that did not finish) is like a missing one: with a
/// network it is downloaded again, instead of failing on every launch.
#[tokio::test]
async fn a_cut_version_json_is_downloaded_again() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let good = json_bytes("bueno");
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/{ID}.json")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(good.clone()))
        .mount(&server)
        .await;
    let manifest = json!({
        "latest": {"release": ID, "snapshot": ID},
        "versions": [{
            "id": ID, "type": "release", "url": format!("{}/{ID}.json", server.uri()),
            "sha1": sha1_hex(&good),
        }],
    });
    core.http()
        .seed_cache(MANIFEST_URL, &manifest.to_string())
        .await;
    core.save_version_json(&good).await.unwrap();
    let local = core.version_json_path(ID).unwrap();
    for cut in [&b""[..], &good[..good.len() / 2]] {
        std::fs::write(&local, cut).unwrap();
        let r = core.resolve_version(ID).await;
        assert!(r.is_ok(), "{} bytes: {}", cut.len(), r.unwrap_err());
        assert_eq!(std::fs::read(&local).unwrap(), good);
    }
}

/// What cannot be downloaded again says what is wrong with the file: a cut version that Mojang
/// does not know (an imported one), or any of them without a network.
#[tokio::test]
async fn a_cut_version_json_that_cannot_be_downloaded_says_so() {
    for offline in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), offline).await;
        if !offline {
            let manifest = json!({ "latest": {"release": "x", "snapshot": "x"}, "versions": [] });
            core.http()
                .seed_cache(MANIFEST_URL, &manifest.to_string())
                .await;
        }
        let good = core.save_version_json(&json_bytes("bueno")).await.unwrap();
        let local = core.version_json_path(&good.id).unwrap();
        std::fs::write(&local, b"{\"id\": \"1.").unwrap();
        let r = core.resolve_version(ID).await;
        assert!(matches!(r, Err(Error::Json { .. })), "{r:?}");
    }
}
