//! "Restart" after an update opens the new version on the data folder that was in use.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::{Core, Options};
use shard_ui::backend::{Backend, CoreActions};
use shard_ui::controller::Actions;

#[test]
fn restart_keeps_the_data_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("my games");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    // As `main` does with `--data-dir`: SHARD_DATA_DIR is not set.
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(data.clone()),
            offline: true,
            secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
            ..Default::default()
        }))
        .unwrap();
    let actions = CoreActions(Backend::new(core, rt.handle().clone()));

    // Stands for the new AppImage: it writes down what it was opened with.
    let app = tmp.path().join("Shard.AppImage");
    let out = tmp.path().join("opened");
    let script = format!(
        "#!/bin/sh\nprintf 'args=[%s] env=[%s]' \"$*\" \"$SHARD_DATA_DIR\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\n",
        out.display()
    );
    std::fs::write(&app, script).unwrap();
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).unwrap();

    actions.restart_update(&app);

    let start = Instant::now();
    while !out.exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "it did not open");
        std::thread::sleep(Duration::from_millis(20));
    }
    let opened = std::fs::read_to_string(&out).unwrap();
    assert!(
        opened.contains(data.to_str().unwrap()),
        "it opened without the data folder {}: {opened}",
        data.display()
    );
}
