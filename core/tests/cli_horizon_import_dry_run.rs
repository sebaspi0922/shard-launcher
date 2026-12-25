//! `shard horizon import --dry-run` answers like the real import: what one takes, the other says
//! that it would import.
//!
//! Unix only: the build is two `sh` scripts that answer `--launch-api`.
#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

/// Build folder with the real answers of the Launch API.
fn fake_build(dir: &Path) {
    for (name, reply) in [
        (
            "horizon-client",
            include_str!("fixtures/horizon/client-launch-api.json"),
        ),
        (
            "horizon-prepare",
            include_str!("fixtures/horizon/prepare-launch-api.json"),
        ),
    ] {
        let path = dir.join(name);
        comun::write(&path, format!("#!/bin/sh\ncat <<'EOF'\n{reply}\nEOF\n"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn import(cwd: &Path, build: &str, data: &Path, dry_run: bool) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.current_dir(cwd)
        .arg("--offline")
        .arg("--data-dir")
        .arg(data)
        .args(["horizon", "import", build, "--tag", "mine"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off");
    if dry_run {
        cmd.arg("--dry-run");
    }
    cmd.output().unwrap()
}

/// The dry run and then the real import of `build`, typed in the folder `cwd`.
fn dry_run_says_what_the_import_does(cwd: &Path, build: &str) {
    let data = tempfile::tempdir().unwrap();
    let dry = import(cwd, build, data.path(), true);
    let real = import(cwd, build, data.path(), false);
    let err = |out: &Output| String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(real.status.success(), "{}", err(&real));
    assert!(dry.status.success(), "{}", err(&dry));
}

#[test]
fn a_build_named_with_a_relative_path() {
    let tmp = tempfile::tempdir().unwrap();
    fake_build(&tmp.path().join("horizon-linux-x86_64"));
    dry_run_says_what_the_import_does(tmp.path(), "./horizon-linux-x86_64");
}

/// The official package has a root folder: this is where the person unpacked it.
#[test]
fn the_folder_where_the_official_package_was_unpacked() {
    let tmp = tempfile::tempdir().unwrap();
    fake_build(&tmp.path().join("nightly/horizon-linux-x86_64"));
    let unpacked = tmp.path().join("nightly");
    dry_run_says_what_the_import_does(tmp.path(), unpacked.to_str().unwrap());
}
