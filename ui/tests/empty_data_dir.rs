//! `SHARD_DATA_DIR` empty is as if it were not there: the app opens the usual data folder, like the
//! command line. The screen is not there: the window cannot open, but the data folder does.

#![cfg(target_os = "linux")]

#[test]
fn an_empty_variable_is_the_usual_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let here = tmp.path().join("here");
    std::fs::create_dir(&here).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_shard-ui"))
        .current_dir(&here)
        .env_clear()
        .env("PATH", "")
        .env("HOME", tmp.path())
        .env("SHARD_DATA_DIR", "")
        .env("DISPLAY", ":9999")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let made = std::fs::read_dir(&here).unwrap().count();
    let data = tmp.path().join(".local/share/shard");
    assert!(
        made == 0 && data.is_dir(),
        "{made} in the current folder; the usual one: {}: {stderr}",
        data.is_dir()
    );
}
