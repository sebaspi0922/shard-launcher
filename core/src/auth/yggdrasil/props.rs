//! Propiedades del inicio de sesión Yggdrasil: solo un 403 de
//! `ForbiddenOperationException` que habla de credenciales se dice «credenciales
//! no válidas»; el resto de rechazos y fallos nunca lo parecen, y nunca sale una
//! sesión de una respuesta incompleta.

use std::time::Duration;

use proptest::prelude::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::net::RetryPolicy;
use crate::proptest_util::config;

/// Lo que dice el mensaje de error del servidor.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Frase {
    Credenciales,
    UsuarioOClave,
    Token,
    Otra,
}

#[derive(Debug, Clone, Copy)]
enum Caja {
    Minusculas,
    Mayusculas,
    Titulo,
}

#[derive(Debug, Clone)]
enum Cuerpo {
    Vacio,
    /// Bytes que casi nunca son JSON.
    Bytes(Vec<u8>),
    Lista,
    Error {
        error: Option<&'static str>,
        mensaje: Option<(String, Frase, Caja, String)>,
    },
    Sesion {
        access: &'static str,
        client: &'static str,
        id: &'static str,
        nombre: &'static str,
    },
}

const ID: &str = "11111111-2222-3333-4444-555555555555";

fn frase() -> impl Strategy<Value = Frase> {
    prop_oneof![
        Just(Frase::Credenciales),
        Just(Frase::UsuarioOClave),
        Just(Frase::Token),
        Just(Frase::Otra),
    ]
}

fn cuerpo() -> impl Strategy<Value = Cuerpo> {
    let mensaje = (
        "[0-9 .:,!]{0,10}",
        frase(),
        prop::sample::select(&[Caja::Minusculas, Caja::Mayusculas, Caja::Titulo][..]),
        "[0-9 .:,!]{0,10}",
    );
    prop_oneof![
        1 => Just(Cuerpo::Vacio),
        1 => Just(Cuerpo::Lista),
        1 => prop::collection::vec(any::<u8>(), 1..16).prop_map(Cuerpo::Bytes),
        6 => (
            prop::option::weighted(
                0.9,
                prop::sample::select(
                    &[
                        "ForbiddenOperationException",
                        "ForbiddenOperationException",
                        "ForbiddenOperationException",
                        "ForbiddenOperationException",
                        "forbiddenoperationexception",
                        "IllegalArgumentException",
                        "",
                    ][..]
                )
            ),
            prop::option::weighted(0.9, mensaje),
        )
            .prop_map(|(error, mensaje)| Cuerpo::Error { error, mensaje }),
        2 => (
            prop::sample::select(&["tok", ""][..]),
            prop::sample::select(&["cli", ""][..]),
            prop::sample::select(&[ID, ID, "00000000-0000-0000-0000-000000000000"][..]),
            prop::sample::select(&["Steve", "Steve", "", "  "][..]),
        )
            .prop_map(|(access, client, id, nombre)| Cuerpo::Sesion {
                access,
                client,
                id,
                nombre,
            }),
    ]
}

fn texto(frase: Frase, caja: Caja) -> &'static str {
    match (frase, caja) {
        (Frase::Credenciales, Caja::Minusculas) => "invalid credentials",
        (Frase::Credenciales, Caja::Mayusculas) => "INVALID CREDENTIALS",
        (Frase::Credenciales, Caja::Titulo) => "Invalid Credentials",
        (Frase::UsuarioOClave, Caja::Minusculas) => "invalid username or password",
        (Frase::UsuarioOClave, Caja::Mayusculas) => "INVALID USERNAME OR PASSWORD",
        (Frase::UsuarioOClave, Caja::Titulo) => "Invalid Username Or Password",
        (Frase::Token, Caja::Minusculas) => "invalid token",
        (Frase::Token, Caja::Mayusculas) => "INVALID TOKEN",
        (Frase::Token, Caja::Titulo) => "Invalid Token",
        (Frase::Otra, Caja::Minusculas) => "internal error",
        (Frase::Otra, Caja::Mayusculas) => "INTERNAL ERROR",
        (Frase::Otra, Caja::Titulo) => "Internal Error",
    }
}

impl Cuerpo {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Cuerpo::Vacio => Vec::new(),
            Cuerpo::Bytes(b) => b.clone(),
            Cuerpo::Lista => b"[]".to_vec(),
            Cuerpo::Error { error, mensaje } => {
                let mut o = serde_json::Map::new();
                if let Some(e) = error {
                    o.insert("error".into(), (*e).into());
                }
                if let Some((antes, frase, caja, despues)) = mensaje {
                    let m = format!("{antes}{}{despues}", texto(*frase, *caja));
                    o.insert("errorMessage".into(), m.into());
                }
                serde_json::to_vec(&o).unwrap()
            }
            Cuerpo::Sesion {
                access,
                client,
                id,
                nombre,
            } => serde_json::to_vec(&serde_json::json!({
                "accessToken": access,
                "clientToken": client,
                "selectedProfile": {"id": id, "name": nombre},
            }))
            .unwrap(),
        }
    }

    /// Un 403 que dice que usuario o contraseña no valen.
    fn dice_credenciales(&self) -> bool {
        matches!(
            self,
            Cuerpo::Error {
                error: Some("ForbiddenOperationException"),
                mensaje: Some((_, Frase::Credenciales | Frase::UsuarioOClave, _, _)),
            }
        )
    }

    fn es_sesion_completa(&self) -> bool {
        matches!(
            self,
            Cuerpo::Sesion { access, client, id, nombre }
                if !access.is_empty() && !client.is_empty() && *id == ID && !nombre.trim().is_empty()
        )
    }
}

fn estado() -> impl Strategy<Value = u16> {
    prop_oneof![
        3 => Just(200u16),
        3 => Just(401u16),
        6 => Just(403u16),
        1 => 201u16..=299,
        1 => 400u16..=499,
        1 => 500u16..=599,
    ]
    .prop_filter("sin cuerpo", |s| !matches!(s, 204 | 205))
}

fn http(dir: &std::path::Path) -> Http {
    Http::new(dir.join("cache"), false).with_retry(RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
    })
}

proptest! {
    #![proptest_config(config(128))]

    /// Para cualquier respuesta del servidor al iniciar sesión:
    /// - «credenciales no válidas» solo con un 403 `ForbiddenOperationException`
    ///   cuyo mensaje (da igual la caja) habla de credenciales o de usuario y
    ///   contraseña; un 401 o cualquier otro fallo no lo parece nunca;
    /// - solo hay sesión con un 2xx que trae tokens y un perfil completos.
    #[test]
    fn el_inicio_de_sesion_distingue_las_credenciales_malas(estado in estado(), cuerpo in cuerpo()) {
        let tmp = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let resultado = rt.block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/authenticate"))
                .respond_with(
                    ResponseTemplate::new(estado).set_body_raw(cuerpo.bytes(), "application/json"),
                )
                .mount(&server)
                .await;
            authenticate(&http(tmp.path()), &server.uri(), "Steve", "clave").await
        });
        let credenciales_malas = estado == 403 && cuerpo.dice_credenciales();
        let con_sesion = (200..300).contains(&estado) && cuerpo.es_sesion_completa();
        match resultado {
            Ok(_) => prop_assert!(con_sesion, "salió una sesión de {estado} {cuerpo:?}"),
            Err(Error::Auth(AuthError::InvalidCredentials)) => {
                prop_assert!(credenciales_malas, "credenciales malas para {estado} {cuerpo:?}")
            }
            Err(e) => {
                prop_assert!(!credenciales_malas, "debía ser credenciales malas, fue {e:?}");
                prop_assert!(!con_sesion, "debía dar sesión, fue {e:?}");
            }
        }
    }
}
