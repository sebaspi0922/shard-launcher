//! El relé del log de `launch --detach` visto desde fuera: el ejecutable
//! `shard __mask-log <log>` recibe el token por el entorno, copia su entrada al
//! final del log y no deja pasar el token. (El cableado de `--detach` que lo
//! arranca se prueba en `lanzamiento_desacoplado.rs`.)

use std::io::Write;
use std::process::{Command, Stdio};

use lcore::launch::LOG_RELAY_ARG;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

/// Variable de entorno por la que el relé recibe el token: es el valor de
/// `LOG_RELAY_SECRET_ENV` en `core/src/launch.rs` (privada a propósito). Si
/// alguien la renombra, este test falla («el token está en el log») en vez de
/// quedar en verde con un relé sin secreto.
const LOG_RELAY_SECRET_ENV: &str = "SHARD_LOG_SECRET";

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Trozo de la salida del juego: el token entero, un prefijo propio suyo,
/// caracteres sacados de él (formen o no el token) o bytes cualquiera.
#[derive(Debug, Clone)]
enum Pieza {
    Token,
    Prefijo(prop::sample::Index),
    DelToken(Vec<prop::sample::Index>),
    Bytes(Vec<u8>),
}

fn pieza() -> impl Strategy<Value = Pieza> {
    prop_oneof![
        3 => Just(Pieza::Token),
        3 => any::<prop::sample::Index>().prop_map(Pieza::Prefijo),
        3 => prop::collection::vec(any::<prop::sample::Index>(), 0..8).prop_map(Pieza::DelToken),
        2 => prop::collection::vec(any::<u8>(), 0..24).prop_map(Pieza::Bytes),
    ]
}

/// Tokens como los de verdad (JWT: base64url y `.`), cortos o de cientos de
/// caracteres; también hexadecimales, con más repeticiones entre sí.
fn token() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[0-9a-f]{6,40}",
        3 => "[A-Za-z0-9._-]{6,40}",
        1 => "[A-Za-z0-9._-]{300,1500}",
    ]
}

fn armar(pieces: &[Pieza], secret: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in pieces {
        match p {
            Pieza::Token => out.extend_from_slice(secret),
            Pieza::Prefijo(i) => out.extend_from_slice(&secret[..1 + i.index(secret.len() - 1)]),
            Pieza::DelToken(ix) => out.extend(ix.iter().map(|i| secret[i.index(secret.len())])),
            Pieza::Bytes(b) => out.extend_from_slice(b),
        }
    }
    out
}

/// Oráculo: cada aparición del token, de izquierda a derecha y sin solapes,
/// por `***`.
fn reemplazar(input: &[u8], secret: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = input;
    while let Some(at) = rest.windows(secret.len()).position(|w| w == secret) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(b"***");
        rest = &rest[at + secret.len()..];
    }
    out.extend_from_slice(rest);
    out
}

proptest! {
    #![proptest_config(config(128))]

    /// Salida del juego con el token repetido, pegado a prefijos suyos y a otros
    /// bytes, sin UTF-8 y con o sin salto final, escrita en trozos (el pipe y el
    /// relé pueden juntarlos: el troceo de las lecturas lo prueba el test
    /// unitario de `relay_masked`): en el log queda lo anterior más esa salida
    /// con `***` donde estaba el token.
    #[test]
    fn el_rele_no_deja_pasar_el_token(
        secret in token(),
        pieces in prop::collection::vec(pieza(), 0..16),
        chunk in 1usize..40,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("latest.log");
        std::fs::write(&log, b"anterior\n").unwrap();

        let input = armar(&pieces, secret.as_bytes());
        let mut expected = b"anterior\n".to_vec();
        expected.extend(reemplazar(&input, secret.as_bytes()));

        let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg(LOG_RELAY_ARG)
            .arg(&log)
            .env(LOG_RELAY_SECRET_ENV, &secret)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("arranca shard");
        {
            let mut stdin = child.stdin.take().unwrap();
            for part in input.chunks(chunk) {
                stdin.write_all(part).unwrap();
                stdin.flush().unwrap();
            }
        }
        prop_assert!(child.wait().unwrap().success());

        let written = std::fs::read(&log).unwrap();
        prop_assert!(!written.windows(secret.len()).any(|w| w == secret.as_bytes()));
        prop_assert_eq!(written, expected);
    }
}
