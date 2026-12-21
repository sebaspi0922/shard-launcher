//! Saving Ajustes against the real core (`lcore` in a temporary folder, no network):
//! several saves launched without waiting never leave in `settings.json` a value earlier
//! than the last one requested (the old write does not finish after the new one).

use std::sync::Arc;

use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestError, TestRunner};
use shard_ui::backend::Backend;
use shard_ui::fixtures::sample_values;
use shard_ui::settings::{SettingsActions, Values};
use shard_ui::settings_backend::CoreSettings;

/// Fixed seed and no persistence: deterministic CI.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Valid and invalid values (memory below the minimum, downloads out of range), with fields
/// of every kind.
fn values() -> impl Strategy<Value = Values> {
    (
        prop_oneof![
            Just(None),
            Just(Some("es".to_owned())),
            Just(Some("en".to_owned()))
        ],
        0..3u8,
        any::<bool>(),
        0..20_000u32,
        prop::collection::vec("[-A-Za-z0-9:+=.]{1,12}", 0..4),
        0..100u32,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(language, close, multiple, memory_mb, jvm_args, concurrency, check_updates, beta)| {
                Values {
                    language,
                    close: match close {
                        0 => lcore::settings::CloseBehavior::Ask,
                        1 => lcore::settings::CloseBehavior::Tray,
                        _ => lcore::settings::CloseBehavior::Quit,
                    },
                    multiple,
                    memory_mb,
                    jvm_args,
                    concurrency,
                    check_updates,
                    update_channel: if beta {
                        lcore::update::UpdateChannel::Beta
                    } else {
                        lcore::update::UpdateChannel::Stable
                    },
                    ..sample_values(None)
                }
            },
        )
}

/// What must end up in `settings.json` for some values (with the core's limits).
fn expected(v: &Values) -> Values {
    Values {
        memory_mb: v.memory_mb.max(512),
        concurrency: v.concurrency.clamp(1, 64),
        ..v.clone()
    }
}

#[test]
fn el_ultimo_guardado_es_el_que_queda() {
    // The UI thread does not run here: what is delivered with `post` is discarded.
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: false,
            threading: true,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().join("datos")),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    // Live tasks with no save in progress.
    let idle = rt.metrics().num_alive_tasks();
    let settings = CoreSettings::new(Backend::new(core.clone(), rt.handle().clone()), "es");

    let mut runner = TestRunner::new(config(12));
    let result = runner.run(&prop::collection::vec(values(), 2..12), |list| {
        // All in a row, without waiting for any to finish. Like the UI, each save carries the
        // fields that changed since the previous one (the first, since what is on disk).
        let mut prev = Values::from_core(&rt.block_on(core.settings()));
        for (n, v) in list.iter().enumerate() {
            settings.save(v, v.diff(&prev), n as u64 + 1);
            prev = v.clone();
        }
        // Waits for the runtime to have no live tasks (all the writes have finished, the old ones
        // too) and reads `settings.json` from disk. No deadline for the assertion: it only cuts if
        // the runtime hangs.
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while rt.metrics().num_alive_tasks() > idle {
            assert!(std::time::Instant::now() < limit, "el runtime no termina");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let want = Values {
            msa_set: false,
            ..expected(list.last().unwrap())
        };
        let on_disk = std::fs::read(core.paths().settings_file()).expect("settings.json");
        let got = Values {
            msa_set: false,
            ..Values::from_core(&serde_json::from_slice(&on_disk).expect("settings.json válido"))
        };
        prop_assert_eq!(got, want, "tras {} guardados seguidos", list.len());
        Ok(())
    });
    match result {
        Ok(()) => {}
        Err(TestError::Fail(why, input)) => panic!("{why}\nentrada mínima: {input:#?}"),
        Err(e) => panic!("{e}"),
    }
}
