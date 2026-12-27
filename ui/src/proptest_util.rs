//! Proptest configuration shared by the unit tests.

use proptest::test_runner::{Config, RngSeed};

/// Fixed seed and no persistence: deterministic CI.
pub(crate) fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}
