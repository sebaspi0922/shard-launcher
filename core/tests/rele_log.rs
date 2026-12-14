//! El relé del log de `launch --detach` visto desde fuera: el ejecutable
//! `shard __mask-log <log>` recibe el token por el entorno, copia su entrada al
//! final del log y no deja pasar el token. (El cableado de `--detach` que lo
//! arranca necesita una cuenta con un token de más de un carácter, que sin red
//! no existe: las cuentas offline usan `0`.)

use std::io::Write;
use std::process::{Command, Stdio};

use lcore::launch::LOG_RELAY_ARG;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

proptest! {
    #![proptest_config(config(24))]

    /// Salida del juego con el token repetido, pegado a otros bytes, sin UTF-8
    /// y con o sin salto final, entregada en trozos: en el log queda lo
    /// anterior más esa salida con `***` donde estaba el token.
    #[test]
    fn el_rele_no_deja_pasar_el_token(
        secret in "[0-9a-f]{6,40}",
        pieces in prop::collection::vec(
            prop_oneof![
                Just(None),
                // Sin dígitos hexadecimales: no forma el token por su cuenta.
                prop::collection::vec(any::<u8>(), 0..24)
                    .prop_map(|b| Some(b.into_iter().map(|c| if c.is_ascii_hexdigit() { b'z' } else { c }).collect::<Vec<u8>>())),
            ],
            0..16,
        ),
        chunk in 1usize..40,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("latest.log");
        std::fs::write(&log, b"anterior\n").unwrap();

        let (mut input, mut expected) = (Vec::new(), b"anterior\n".to_vec());
        for piece in &pieces {
            match piece {
                None => {
                    input.extend_from_slice(secret.as_bytes());
                    expected.extend_from_slice(b"***");
                }
                Some(noise) => {
                    input.extend_from_slice(noise);
                    expected.extend_from_slice(noise);
                }
            }
        }

        let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg(LOG_RELAY_ARG)
            .arg(&log)
            .env("SHARD_LOG_SECRET", &secret)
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
