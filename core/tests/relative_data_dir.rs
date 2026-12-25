//! With a relative data folder (`--data-dir target/sample-data`, as CONTRIBUTING.md says) the game
//! gets paths that hold from its own folder, where it runs. With a fake Java, no network.

#![cfg(unix)]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::{Duration, Instant};

use comun::{escribir_version_falsa, write};
use lcore::paths::Paths;

#[test]
fn the_game_finds_its_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Installed: with its client, there is nothing left to download.
    let data = Paths::new(dir.join("data"));
    escribir_version_falsa(
        &data,
        "http://no-network.invalid",
        b"jar",
        Some("--gameDir ${game_directory} --assetsDir ${assets_root}"),
    );
    write(data.versions_dir().join("falsa/falsa.jar"), b"jar");

    // Java says which of the paths it was given are not there.
    let (java, seen) = (dir.join("java"), dir.join("seen"));
    let script = format!(
        "#!/bin/sh\nfor a; do\n  case $last in -cp|--gameDir|--assetsDir)\n    \
         [ -e \"$a\" ] && echo \"$last ok\" || echo \"$last missing: $a\";;\n  esac\n  last=$a\n\
         done > '{0}.part'\nmv '{0}.part' '{0}'\n",
        seen.display()
    );
    write(&java, script);
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    let shard = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .current_dir(dir)
            .args(["--data-dir", "data", "--offline"])
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "shard {args:?}: {stderr}");
    };
    shard(&["account", "add-offline", "Player"]);
    shard(&["instance", "create", "Fake", "--mc", "falsa"]);
    let java = java.to_str().unwrap();
    shard(&["instance", "set", "fake", "java-path", java]);
    let _ = std::fs::remove_file(&seen);
    shard(&["launch", "fake", "--detach"]);

    let limit = Instant::now() + Duration::from_secs(60);
    while !seen.exists() {
        assert!(Instant::now() < limit, "the game did not open");
        std::thread::sleep(Duration::from_millis(20));
    }
    let seen = std::fs::read_to_string(&seen).unwrap();
    assert_eq!(seen, "-cp ok\n--gameDir ok\n--assetsDir ok\n");
}
