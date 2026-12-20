//! Properties of the Yggdrasil login: only a 403 `ForbiddenOperationException` that talks
//! about credentials is reported as «credenciales no válidas» (invalid credentials); the
//! other rejections and failures never look like it, and a session never comes out of an
//! incomplete response.

use std::time::Duration;

use proptest::prelude::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::net::RetryPolicy;
use crate::proptest_util::config;

/// What the server's error message says.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Frase {
    Credenciales,
    /// A bare "credential", without a whole "invalid credentials".
    Credencial,
    /// "credentials" in another sentence.
    Desajuste,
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
    /// Bytes that are almost never JSON.
    Bytes(Vec<u8>),
    Lista,
    Error {
        error: Option<&'static str>,
        mensaje: Option<(String, Frase, Caja, String)>,
    },
    /// A full session with, at most, one broken field.
    Sesion {
        roto: Option<Campo>,
    },
}

/// The field that is broken in a session: each one separately, so that the validation of
/// each is exercised in many cases.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Campo {
    Access,
    Client,
    IdNulo,
    /// Empty or blank name.
    Nombre(&'static str),
}

const ID: &str = "11111111-2222-3333-4444-555555555555";

fn frase() -> impl Strategy<Value = Frase> {
    prop_oneof![
        Just(Frase::Credenciales),
        Just(Frase::Credencial),
        Just(Frase::Desajuste),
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
        2 => sesion(),
    ]
}

/// Full session (a third) or with a single broken field.
fn sesion() -> impl Strategy<Value = Cuerpo> {
    prop_oneof![
        1 => Just(None),
        1 => Just(Some(Campo::Access)),
        1 => Just(Some(Campo::Client)),
        1 => Just(Some(Campo::IdNulo)),
        1 => prop::sample::select(&["", "  "][..]).prop_map(|n| Some(Campo::Nombre(n))),
    ]
    .prop_map(|roto| Cuerpo::Sesion { roto })
}

fn texto(frase: Frase, caja: Caja) -> &'static str {
    match (frase, caja) {
        (Frase::Credenciales, Caja::Minusculas) => "invalid credentials",
        (Frase::Credenciales, Caja::Mayusculas) => "INVALID CREDENTIALS",
        (Frase::Credenciales, Caja::Titulo) => "Invalid Credentials",
        (Frase::Credencial, Caja::Minusculas) => "bad credential",
        (Frase::Credencial, Caja::Mayusculas) => "BAD CREDENTIAL",
        (Frase::Credencial, Caja::Titulo) => "Bad Credential",
        (Frase::Desajuste, Caja::Minusculas) => "credentials mismatch",
        (Frase::Desajuste, Caja::Mayusculas) => "CREDENTIALS MISMATCH",
        (Frase::Desajuste, Caja::Titulo) => "Credentials Mismatch",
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
            Cuerpo::Sesion { roto } => {
                let (mut access, mut client, mut id, mut nombre) = ("tok", "cli", ID, "Steve");
                match roto {
                    Some(Campo::Access) => access = "",
                    Some(Campo::Client) => client = "",
                    Some(Campo::IdNulo) => id = "00000000-0000-0000-0000-000000000000",
                    Some(Campo::Nombre(n)) => nombre = n,
                    None => {}
                }
                serde_json::to_vec(&serde_json::json!({
                    "accessToken": access,
                    "clientToken": client,
                    "selectedProfile": {"id": id, "name": nombre},
                }))
                .unwrap()
            }
        }
    }

    /// A 403 saying that the user or password is not valid.
    fn dice_credenciales(&self) -> bool {
        matches!(
            self,
            Cuerpo::Error {
                error: Some("ForbiddenOperationException"),
                mensaje: Some((
                    _,
                    Frase::Credenciales
                        | Frase::Credencial
                        | Frase::Desajuste
                        | Frase::UsuarioOClave,
                    _,
                    _
                )),
            }
        )
    }

    fn es_sesion_completa(&self) -> bool {
        matches!(self, Cuerpo::Sesion { roto: None })
    }
}

fn estado() -> impl Strategy<Value = u16> {
    prop_oneof![
        3 => Just(200u16),
        3 => Just(401u16),
        6 => Just(403u16),
        1 => 201u16..=299,
        1 => 300u16..=399,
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

/// Logs in against a server that always answers `estado` and `cuerpo`.
fn iniciar(estado: u16, cuerpo: &Cuerpo) -> Result<Credentials, Error> {
    let tmp = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/authserver/authenticate"))
            .respond_with(
                ResponseTemplate::new(estado).set_body_raw(cuerpo.bytes(), "application/json"),
            )
            .mount(&server)
            .await;
        authenticate(&http(tmp.path()), &server.uri(), "Steve", "clave").await
    })
}

proptest! {
    #![proptest_config(config(64))]

    /// For any server response to the login:
    /// - «credenciales no válidas» only with a 403 `ForbiddenOperationException` whose message
    ///   (case does not matter) talks about credentials or user and password; a 401 or any
    ///   other failure never looks like it;
    /// - there is a session only with a 2xx that brings complete tokens and profile.
    #[test]
    fn el_inicio_de_sesion_distingue_las_credenciales_malas(estado in estado(), cuerpo in cuerpo()) {
        let resultado = iniciar(estado, &cuerpo);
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

    /// With a 2xx and a session (full or with a single broken field) the result is a session
    /// if and only if nothing is missing: without an access token, without a client token,
    /// with the null UUID or with a blank name there is no session.
    #[test]
    fn un_2xx_solo_da_sesion_si_esta_completa(estado in 200u16..=299, cuerpo in sesion()) {
        prop_assume!(!matches!(estado, 204 | 205));
        let resultado = iniciar(estado, &cuerpo);
        prop_assert!(
            resultado.is_ok() == cuerpo.es_sesion_completa(),
            "{estado} {cuerpo:?}: {:?}",
            resultado.as_ref().map(|_| ())
        );
    }

    /// A 403 is «credenciales no válidas» if and only if the error is exactly
    /// `ForbiddenOperationException` and the message talks about credentials or user and
    /// password (case and surrounding text do not matter). It fixes the status and varies the
    /// error type so that each phrase, "invalid username or password" included, comes out with
    /// each type, and so that an `IllegalArgumentException` with "invalid credentials" is not
    /// taken for bad credentials.
    #[test]
    fn un_403_reconoce_toda_frase_de_credenciales_solo_con_forbidden(
        error in prop_oneof![
            4 => Just(Some("ForbiddenOperationException")),
            1 => Just(Some("forbiddenoperationexception")),
            2 => Just(Some("IllegalArgumentException")),
            1 => Just(Some("")),
            1 => Just(None),
        ],
        antes in "[0-9 .:,!]{0,10}",
        frase in frase(),
        caja in prop::sample::select(&[Caja::Minusculas, Caja::Mayusculas, Caja::Titulo][..]),
        despues in "[0-9 .:,!]{0,10}",
    ) {
        let cuerpo = Cuerpo::Error { error, mensaje: Some((antes, frase, caja, despues)) };
        let esperado = error == Some("ForbiddenOperationException")
            && matches!(
                frase,
                Frase::Credenciales | Frase::Credencial | Frase::Desajuste | Frase::UsuarioOClave
            );
        let resultado = iniciar(403, &cuerpo);
        prop_assert!(
            matches!(resultado, Err(Error::Auth(AuthError::InvalidCredentials))) == esperado,
            "{cuerpo:?}: {:?}",
            resultado.as_ref().map(|_| ())
        );
    }

    /// With a full session but a status that is not 2xx (3xx, 4xx or 5xx, 401 and 403
    /// included) neither a session nor «credenciales no válidas» ever comes out: a good body
    /// does not save a response that is not a success.
    #[test]
    fn un_estado_que_no_es_2xx_nunca_da_sesion(estado in 300u16..=599) {
        let resultado = iniciar(estado, &Cuerpo::Sesion { roto: None });
        match resultado {
            Ok(_) => prop_assert!(false, "salió una sesión de un {estado}"),
            Err(Error::Auth(AuthError::InvalidCredentials)) => {
                prop_assert!(false, "un {estado} sin mensaje no son credenciales malas")
            }
            Err(_) => {}
        }
    }
}
