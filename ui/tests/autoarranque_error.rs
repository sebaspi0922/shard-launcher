//! Linux autostart: if the disk fails, `set` gives `Error::Io` with the folder and not an
//! `InvalidInput` (the UI says whether it is permission, full disk...). And it opens Shard with
//! the data folder it was turned on in. After updating by hand into another folder, it does not say
//! that Shard opens at login when the program it would open is gone.
//!
//! It is the only `#[test]` in the file (it touches process environment variables and does
//! not run in parallel with anything that reads them).
#![cfg(target_os = "linux")]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lcore::{Core, Options};
use shard_ui::autostart_linux;
use shard_ui::backend::Backend;
use shard_ui::settings::SettingsActions;
use shard_ui::settings_backend::CoreSettings;

#[test]
fn si_falla_el_disco_el_autoarranque_dice_io() {
    let t = tempfile::tempdir().unwrap();
    // A file where the folder should be: nothing can be created under it.
    let archivo = t.path().join("config");
    std::fs::write(&archivo, b"x").unwrap();
    // SAFETY: no other thread of the process reads the environment while the test runs.
    unsafe {
        // The entry of an earlier Shard in `~/.config` is deleted: not the one of whoever runs this.
        std::env::set_var("HOME", t.path());
        std::env::set_var("XDG_CONFIG_HOME", &archivo);
        std::env::set_var("HOST_XDG_CONFIG_HOME", &archivo);
    }
    let e = autostart_linux::set(true, None).expect_err("no se puede escribir bajo un archivo");
    assert_eq!(e.kind(), "io", "{e}");
    assert!(e.to_string().contains("config"), "lleva la carpeta: {e}");
    // Disabling with nothing to delete does not fail.
    assert!(!autostart_linux::set(false, None).unwrap());

    let config = t.path().join("config2");
    // SAFETY: as above.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &config);
        std::env::set_var("HOST_XDG_CONFIG_HOME", &config);
    }
    let entry = config.join("autostart/Shard.desktop");
    autostart_keeps_the_data_folder(t.path(), &entry);
    autostart_is_not_on_for_a_program_that_is_gone(t.path(), &entry);
}

/// The earlier version left its entry, and its folder was deleted after extracting the new one.
fn autostart_is_not_on_for_a_program_that_is_gone(dir: &Path, entry: &Path) {
    let old = dir.join("Shard 0.2.0 (100%)/shard-ui");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, "").unwrap();
    let argv = [old.to_str().unwrap(), autostart_linux::BACKGROUND_ARG];
    let exec = autostart_linux::exec_line(&argv);
    std::fs::write(entry, autostart_linux::desktop_entry(&exec)).unwrap();
    assert!(autostart_linux::is_enabled().unwrap(), "{exec}");
    std::fs::remove_file(&old).unwrap();
    assert!(!autostart_linux::is_enabled().unwrap(), "{exec}");
    // Turned on again, it is the program that is running.
    assert!(autostart_linux::set(true, None).unwrap());
    assert!(autostart_linux::is_enabled().unwrap());
}

/// Shard opened with `--data-dir` and turned on to start with the session opens that library.
fn autostart_keeps_the_data_folder(dir: &Path, entry: &Path) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let exec = |data: &Path| {
        let core = rt
            .block_on(Core::open(Options {
                data_dir: Some(data.to_owned()),
                offline: true,
                secrets: Some(Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            }))
            .unwrap();
        let _ = std::fs::remove_file(entry);
        CoreSettings::new(Backend::new(core, rt.handle().clone()), "es").set_autostart(true);
        let start = Instant::now();
        // It is written whole, with a `rename`.
        while !entry.exists() {
            assert!(start.elapsed() < Duration::from_secs(10), "nobody wrote it");
            std::thread::sleep(Duration::from_millis(5));
        }
        let text = std::fs::read_to_string(entry).unwrap();
        assert!(autostart_linux::is_ours(&text), "{text}");
        let exec = text.lines().find(|l| l.starts_with("Exec=")).unwrap();
        exec.to_owned()
    };
    let own = dir.join("my library");
    let line = exec(&own);
    let expected = format!(" --data-dir \"{}\" --background", own.display());
    assert!(
        line.ends_with(&expected),
        "it opens another library: {line}"
    );
    // The folder that Shard opens on its own is not written down.
    let data = dir.join("data");
    // SAFETY: the tasks of the runtime do not read the environment.
    unsafe {
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("HOST_XDG_DATA_HOME", &data);
    }
    let line = exec(&data.join("shard"));
    assert!(!line.contains("--data-dir"), "{line}");
}
