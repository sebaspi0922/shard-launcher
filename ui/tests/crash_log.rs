//! When Shard closes on its own, `<data>/logs/launcher-crash.log` says why, without the data of
//! the person and without growing for ever.

use shard_ui::crash_log::{self, FILE, MAX_FILE};

/// The panic hook belongs to the whole process, so everything about it goes in one test.
#[test]
fn a_panic_is_written_down() {
    let data = tempfile::tempdir().unwrap();
    let logs = data.path().join("logs");
    crash_log::install(logs.clone());
    let panics = |f: fn()| {
        let thread = std::thread::Builder::new().name("somebody".into());
        assert!(thread.spawn(f).unwrap().join().is_err());
        std::fs::read_to_string(logs.join(FILE)).expect("the record")
    };

    let text = panics(|| panic!("fixed text"));
    assert!(text.contains("panic in thread somebody at "), "{text}");
    assert!(text.contains("crash_log.rs:"), "where: {text}");
    assert!(text.contains("\nfixed text\n"), "what: {text}");
    assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
    // The trace reaches where it panicked. Without debug info, as in the CI, Windows gives the
    // functions of this file the name of another one: there, the one of `core` that they call.
    let frame = if cfg!(windows) {
        "core::panicking::panic_fmt"
    } else {
        "a_panic_is_written_down"
    };
    assert!(text.contains(frame), "trace: {text}");

    let text = panics(|| panic!("reading the account: {:?}", ("Ana", 42)));
    assert!(text.contains("\nfixed text\n"), "the first one stays");
    assert!(text.contains("reading the account: (\"…\", 42)"), "{text}");
    assert!(!text.contains("Ana"), "{text}");

    // Full, it starts again with the new one.
    std::fs::write(logs.join(FILE), "x".repeat(MAX_FILE)).unwrap();
    let text = panics(|| panic!("the last one"));
    assert!(text.len() < MAX_FILE / 2, "{}", text.len());
    assert!(
        text.starts_with("--- ") && text.contains("\nthe last one\n"),
        "{text}"
    );
}

/// The app itself, with a screen that does not answer and with none.
#[cfg(target_os = "linux")]
#[test]
fn a_window_that_cannot_open_is_written_down() {
    for display in [":9999", ""] {
        let data = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_shard-ui"))
            .env_clear()
            .env("PATH", "")
            .env("HOME", data.path())
            .env("DISPLAY", display)
            .arg("--data-dir")
            .arg(data.path())
            .output()
            .unwrap();
        assert!(!out.status.success());
        let text = std::fs::read_to_string(data.path().join("logs").join(FILE))
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        assert!(text.contains("the window could not open\n"), "{text}");
    }
}
