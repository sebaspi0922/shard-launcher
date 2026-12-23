//! Several Shard processes (the app with its scheduler, the CLI, the MCP) make backups of the
//! same instance: neither one's zip nor its entry in `backups.json` is lost.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

const PROCESSES: usize = 8;

fn shard(data: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json"])
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run(data: &Path, args: &[&str]) -> Value {
    let out = shard(data, args).output().expect("shard starts");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{args:?}: {text}");
    serde_json::from_str(&text).expect("JSON")
}

#[test]
fn copies_made_at_once_are_all_whole_and_all_listed() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let made = run(data, &["instance", "create", "Prueba", "--mc", "1.21.1"]);
    let id = made["id"].as_str().unwrap();
    let region = data.join("instances").join(id).join("game/saves/m/region");
    std::fs::create_dir_all(&region).unwrap();
    for i in 0..100 {
        std::fs::write(region.join(format!("r.{i}.mca")), vec![i as u8; 4096]).unwrap();
    }

    let labels: Vec<String> = (0..PROCESSES).map(|n| format!("copy {n}")).collect();
    let children: Vec<_> = labels
        .iter()
        .map(|label| {
            shard(data, &["backup", "create", id, "--label", label])
                .spawn()
                .expect("shard starts")
        })
        .collect();
    for child in children {
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
    }

    let list = run(data, &["backup", "list", id]);
    let list = list.as_array().unwrap();
    let mut listed: Vec<&str> = list.iter().filter_map(|b| b["label"].as_str()).collect();
    listed.sort();
    assert_eq!(listed, labels, "{list:#?}");
    for b in list {
        let zip = format!("backups/{id}/{}.zip", b["id"].as_str().unwrap());
        let file = std::fs::File::open(data.join(zip)).unwrap();
        let mut zip = zip::ZipArchive::new(file).expect("whole zip");
        for i in 0..zip.len() {
            std::io::copy(&mut zip.by_index(i).unwrap(), &mut std::io::sink()).expect("good CRC");
        }
    }
}
