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
    /// «credential» suelto, sin «invalid credentials» entero.
    Credencial,
    /// «credentials» en otra frase.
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
    /// Bytes que casi nunca son JSON.
    Bytes(Vec<u8>),
    Lista,
    Error {
        error: Option<&'static str>,
        mensaje: Option<(String, Frase, Caja, String)>,
    },
    /// Una sesión completa con, como mucho, un campo roto.
    Sesion {
        roto: Option<Campo>,
    },
}

/// El campo que se rompe en una sesión: cada uno por separado, para que la
/// validación de cada uno se ejercite en muchos casos.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Campo {
    Access,
    Client,
    IdNulo,
    /// Nombre vacío o en blanco.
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

/// Sesión completa (un tercio) o con un solo campo roto.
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

    /// Un 403 que dice que usuario o contraseña no valen.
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

/// Inicia sesión contra un servidor que responde siempre `estado` y `cuerpo`.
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

    /// Para cualquier respuesta del servidor al iniciar sesión:
    /// - «credenciales no válidas» solo con un 403 `ForbiddenOperationException`
    ///   cuyo mensaje (da igual la caja) habla de credenciales o de usuario y
    ///   contraseña; un 401 o cualquier otro fallo no lo parece nunca;
    /// - solo hay sesión con un 2xx que trae tokens y un perfil completos.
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

    /// Con un 2xx y una sesión (completa o con un solo campo roto) el resultado
    /// es sesión si y solo si no falta nada: sin token de acceso, sin token de
    /// cliente, con el UUID nulo o con el nombre en blanco no hay sesión.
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

    /// Un 403 es «credenciales no válidas» si y solo si el error es exactamente
    /// `ForbiddenOperationException` y el mensaje habla de credenciales o de
    /// usuario y contraseña (da igual la caja ni lo que lo rodee). Fija el
    /// estado y varía el tipo de error para que cada frase, «invalid username
    /// or password» incluida, salga con cada tipo, y que un `IllegalArgumentException`
    /// con «invalid credentials» no se tome por credenciales malas.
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

    /// Con una sesión completa pero un estado que no es 2xx (3xx, 4xx o 5xx,
    /// 401 y 403 incluidos) nunca sale sesión ni «credenciales no válidas»:
    /// el cuerpo bueno no salva a una respuesta que no es un éxito.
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
