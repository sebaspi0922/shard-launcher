//! Configuración común de los tests de propiedades: semilla fija para que CI
//! sea determinista y pocos casos para que no se alargue.

use proptest::test_runner::{Config, RngSeed};

pub fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x5348_4152_44),
        failure_persistence: None,
        ..Config::default()
    }
}
