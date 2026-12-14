//! Propiedades de `vanilla_version` sin red o con la red rota: en modo offline
//! no se pide nada, sin conexión vale el JSON local y una respuesta mala nunca
//! sustituye al JSON local. El espacio es finito (2 x 2 x 3 x 5 = 60
//! combinaciones), así que se recorre entero: la cobertura no depende de una
//! semilla.

use std::time::Duration;

use serde_json::{Value, json};
use sha1::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::launcher::Options;
use crate::net::RetryPolicy;

const ID: &str = "1.21.1";

/// Qué hace el servidor de Mojang con la petición del JSON de la versión.
#[derive(Debug, Clone, Copy)]
enum Servidor {
    /// 200 con el JSON nuevo, que coincide con el SHA-1 del manifiesto.
    Bueno,
    /// 200 con un cuerpo que no coincide con el SHA-1 del manifiesto.
    CuerpoMalo,
    NoEncontrado,
    Error500,
    /// Nadie escucha en el puerto: error de conexión.
    Caido,
}

/// Qué SHA-1 trae el manifiesto en caché para esta versión.
#[derive(Debug, Clone, Copy)]
enum Sha1 {
    Ausente,
    /// El del JSON local (solo tiene sentido si hay JSON local).
    Igual,
    /// Otro: el del JSON nuevo, o uno cualquiera si el servidor responde mal.
    Distinto,
}

fn sha1_hex(bytes: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(bytes))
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

async fn core(dir: &std::path::Path, offline: bool) -> Core {
    Core::open(Options {
        data_dir: Some(dir.join("datos")),
        offline,
        secrets: Some(std::sync::Arc::new(crate::secrets::MemoryStore::default())),
        retry: Some(RetryPolicy {
            max_attempts: 1,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        }),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Un puerto de loopback que acepta la conexión y la cierra sin responder:
/// la petición falla con error de red (sin depender de que el sistema rechace
/// rápido una conexión a un puerto cerrado, ni de que nadie más tome el puerto).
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

/// Para toda combinación de modo (offline o no), JSON local (ausente o
/// presente), SHA-1 del manifiesto en caché y respuesta del servidor:
///
/// - offline: la red recibe 0 peticiones y sale el JSON local, o
///   `Offline` si no hay;
/// - con JSON local al día (mismo SHA-1 o sin SHA-1): no se descarga;
/// - desactualizado: se descarga lo bueno y se guarda; sin conexión vale
///   el local; un 404/500 o un cuerpo con otro SHA-1 son error y el JSON
///   local queda intacto (nunca se usa ni se guarda una respuesta mala).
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
    let core = core(dir.path(), offline).await;
    let local_raw = json_bytes(&format!("local-{clase}"));
    let nuevo_raw = json_bytes(&format!("nuevo-{clase}"));
    if hay_local {
        core.save_version_json(&local_raw).await.unwrap();
    }

    // Lo que sirve el servidor cuando responde 200, y el SHA-1 que declara
    // el manifiesto (`otra cosa` no coincide con ninguno de los dos JSON).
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
            // Responde 200: vale si no hay SHA-1 o coincide con el cuerpo.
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
            // Sin conexión vale el local, aunque esté desactualizado.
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
