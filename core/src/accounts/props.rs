//! Properties of a Shard account's session: a token that the server rejected never reaches
//! the game, the renewed one is saved and a failure does not change what is stored.

use std::sync::Arc;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::Options;
use crate::net::RetryPolicy;
use crate::proptest_util::config;
use crate::secrets::{MemoryStore, SecretStore};

const UUID: &str = "11111111222233334444555555555555";

/// What `validate` answers to the stored token.
#[derive(Debug, Clone, Copy)]
enum Validate {
    Vale,
    Caducado(u16),
    /// A server error (or a success that is not the 204).
    Falla(u16),
}

/// What `refresh` answers.
#[derive(Debug, Clone, Copy)]
enum Refresh {
    Bien,
    Rechaza(u16),
    Falla(u16),
    CuerpoMalo,
}

fn validate() -> impl Strategy<Value = Validate> {
    prop_oneof![
        Just(Validate::Vale),
        prop::sample::select(&[401u16, 403][..]).prop_map(Validate::Caducado),
        prop::sample::select(&[200u16, 202, 400, 404, 500, 503][..]).prop_map(Validate::Falla),
    ]
}

fn refresh() -> impl Strategy<Value = Refresh> {
    prop_oneof![
        3 => Just(Refresh::Bien),
        1 => prop::sample::select(&[401u16, 403][..]).prop_map(Refresh::Rechaza),
        1 => prop::sample::select(&[400u16, 500, 503][..]).prop_map(Refresh::Falla),
        1 => Just(Refresh::CuerpoMalo),
    ]
}

fn sesion(token: &str) -> serde_json::Value {
    json!({
        "accessToken": token,
        "clientToken": "SHARD_CLIENT",
        "selectedProfile": {"id": UUID, "name": "JugadorShard"},
    })
}

fn token_guardado(secrets: &MemoryStore, id: &str) -> String {
    let json = secrets.get(&shard_service(), id).unwrap().unwrap();
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    json["credentials"]["accessToken"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The `accessToken`s of the requests to `ruta`.
async fn tokens_enviados(server: &MockServer, ruta: &str) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == ruta)
        .map(|r| {
            let cuerpo: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            cuerpo["accessToken"].as_str().unwrap().to_owned()
        })
        .collect()
}

proptest! {
    #![proptest_config(config(24))]

    /// A Shard account, launched several times with whatever the server answers to `validate`
    /// and `refresh` each time:
    /// - with the 204 the stored token is used and no other is requested;
    /// - if `validate` rejects it (401/403) it is renewed with the stored token and, if that
    ///   goes well, the new one is used and saved; if `refresh` rejects it, the session
    ///   expired; the old token never reaches the game;
    /// - a server failure (or an odd response) is an error and what is stored does not change.
    #[test]
    fn la_sesion_shard_solo_usa_tokens_que_el_servidor_acepta(
        rondas in prop::collection::vec((validate(), refresh()), 1..5),
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let server = MockServer::start().await;
            let secrets = Arc::new(MemoryStore::default());
            let core = Core::open(Options {
                data_dir: Some(tmp.path().join("datos")),
                secrets: Some(secrets.clone()),
                retry: Some(RetryPolicy {
                    max_attempts: 2,
                    base_delay: Duration::from_millis(1),
                    max_delay: Duration::from_millis(2),
                }),
                ..Options::default()
            })
            .await
            .unwrap();
            core.update_settings(|s| s.yggdrasil_base_url = Some(server.uri()))
                .await
                .unwrap();
            Mock::given(method("POST"))
                .and(path("/authserver/authenticate"))
                .respond_with(ResponseTemplate::new(200).set_body_json(sesion("T0")))
                .mount(&server)
                .await;
            let cuenta = core.add_shard_account("Steve", "clave").await.unwrap();
            let mut actual = "T0".to_owned();

            for (n, (v, r)) in rondas.iter().enumerate() {
                let nuevo = format!("T{}", n + 1);
                server.reset().await;
                let estado_validate = match v {
                    Validate::Vale => 204,
                    Validate::Caducado(s) | Validate::Falla(s) => *s,
                };
                Mock::given(method("POST"))
                    .and(path("/authserver/validate"))
                    .respond_with(ResponseTemplate::new(estado_validate))
                    .mount(&server)
                    .await;
                let respuesta = match r {
                    Refresh::Bien => ResponseTemplate::new(200).set_body_json(sesion(&nuevo)),
                    Refresh::Rechaza(s) | Refresh::Falla(s) => ResponseTemplate::new(*s),
                    Refresh::CuerpoMalo => ResponseTemplate::new(200).set_body_json(json!({"x": 1})),
                };
                Mock::given(method("POST"))
                    .and(path("/authserver/refresh"))
                    .respond_with(respuesta)
                    .mount(&server)
                    .await;

                let resultado = core.session(Some(&cuenta.id)).await;
                // The stored token is always asked about; the old one is only renewed if `validate`
                // rejected it.
                let preguntados = tokens_enviados(&server, "/authserver/validate").await;
                prop_assert!(
                    !preguntados.is_empty() && preguntados.iter().all(|t| *t == actual),
                    "no preguntó por el token guardado {actual}: {preguntados:?}"
                );
                let renovados = tokens_enviados(&server, "/authserver/refresh").await;
                match (v, r) {
                    (Validate::Vale, _) => {
                        prop_assert!(renovados.is_empty(), "renovó con un token válido");
                        let sesion = resultado.unwrap();
                        prop_assert_eq!(sesion.access_token.expose(), actual.as_str());
                    }
                    (Validate::Caducado(_), Refresh::Bien) => {
                        prop_assert!(!renovados.is_empty() && renovados.iter().all(|t| *t == actual));
                        let sesion = resultado.unwrap();
                        prop_assert_eq!(sesion.access_token.expose(), nuevo.as_str());
                        actual = nuevo;
                    }
                    (Validate::Caducado(_), Refresh::Rechaza(_)) => {
                        prop_assert!(
                            matches!(resultado, Err(Error::Auth(AuthError::SessionExpired))),
                            "{resultado:?}"
                        );
                    }
                    (Validate::Caducado(_), _) => {
                        prop_assert!(resultado.is_err(), "lanzó con el token rechazado");
                    }
                    (Validate::Falla(_), _) => {
                        prop_assert!(renovados.is_empty(), "renovó sin saber si caducó");
                        prop_assert!(resultado.is_err(), "lanzó sin saber si el token vale");
                    }
                }
                // What is stored is the last good token, whatever happens.
                prop_assert_eq!(token_guardado(&secrets, &cuenta.id), actual.clone());
            }
            Ok(())
        })?;
    }
}
