//! `Core::start_hosted_server` relaunches the current executable as the hosted
//! server's supervisor (`__host-run`). In the app that executable is `shard-ui`, so it
//! has to run that mode instead of rejecting it as an unknown argument.

use lcore::hosting::{HOST_RUN_ARG, RunRecord, RunState};

#[test]
fn shard_ui_runs_the_hosted_server_supervisor() {
    let data = tempfile::tempdir().unwrap();
    // Same layout as a real server: `<data>/hosting/<id>`.
    let dir = data.path().join("hosting").join("srv");
    std::fs::create_dir_all(dir.join("server")).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_shard-ui"))
        .arg(HOST_RUN_ARG)
        .arg(&dir)
        .arg("--")
        .arg(dir.join("no-such-server"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The supervisor took the folder and wrote down why the server did not start.
    let record = std::fs::read(dir.join(".run.json"))
        .unwrap_or_else(|e| panic!("no .run.json ({e}); exit {:?}: {stderr}", out.status));
    let record: RunRecord = serde_json::from_slice(&record).unwrap();
    assert_eq!(record.state, RunState::Failed, "{stderr}");
    assert!(record.error.is_some(), "{record:?}");
    assert_eq!(out.status.code(), Some(1), "{stderr}");
}
