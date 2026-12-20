//! The `launch --detach` log relay seen from outside: the executable
//! `shard __mask-log <log>` receives the token through the environment, copies its input to
//! the end of the log and does not let the token through. (The `--detach` wiring that
//! starts it is tested in `lanzamiento_desacoplado.rs`.)

use std::io::Write;
use std::process::{Command, Stdio};

use lcore::launch::LOG_RELAY_ARG;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

/// Environment variable through which the relay receives the token: it is the value of
/// `LOG_RELAY_SECRET_ENV` in `core/src/launch.rs` (private on purpose). If
/// someone renames it, this test fails ("the token is in the log") instead of
/// staying green with a relay without a secret.
const LOG_RELAY_SECRET_ENV: &str = "SHARD_LOG_SECRET";

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Chunk of the game's output: the whole token, a proper prefix of it,
/// characters taken from it (whether or not they form the token) or any bytes.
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

/// Tokens like the real ones (JWT: base64url and `.`), short or hundreds of
/// characters long; also hexadecimal ones, with more repetitions among themselves.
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

/// Oracle: each occurrence of the token, from left to right and without overlaps,
/// replaced by `***`.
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

    /// Game output with the token repeated, stuck to prefixes of it and to other
    /// bytes, not UTF-8 and with or without a trailing newline, written in chunks (the pipe and
    /// the relay may merge them: the splitting of the reads is tested by the unit test
    /// of `relay_masked`): the log ends up with the previous content plus that output
    /// with `***` where the token was.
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
