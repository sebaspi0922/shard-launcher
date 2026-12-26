//! `shard horizon update` keeps the previous build "in case the new one does not start":
//! `instance set <inst> loader-version <tag>` puts the instance back on it, also when the new
//! one is for another Minecraft. Fake builds; wiremock serves the release list.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod comun;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OLD: &str = "nightly-2026-12-13-7ec3f5b";

fn shard(dir: &Path, args: &[&str]) -> (i32, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(dir.join("data"))
        .arg("--json")
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("HOME", dir.join("home"))
        .env("RUST_LOG", "off")
        .output()
        .expect("shard starts");
    let text = String::from_utf8_lossy(&out.stdout);
    let json = serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text.into_owned()));
    (out.status.code().unwrap(), json)
}

async fn run(dir: &Path, args: &[&str]) -> (i32, Value) {
    let dir = dir.to_path_buf();
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        shard(&dir, &args.iter().map(String::as_str).collect::<Vec<_>>())
    })
    .await
    .unwrap()
}

async fn ok(dir: &Path, args: &[&str]) -> Value {
    let (code, json) = run(dir, args).await;
    assert_eq!(code, 0, "{args:?}: {json}");
    json
}

/// A build folder whose two programs answer `--launch-api` for Minecraft `mc`.
fn fake_build(dir: &Path, mc: &str) {
    for (name, api) in [
        (
            "horizon-client",
            include_str!("fixtures/horizon/client-launch-api.json"),
        ),
        (
            "horizon-prepare",
            include_str!("fixtures/horizon/prepare-launch-api.json"),
        ),
    ] {
        let api = api.replace(r#""minecraft": "26.3""#, &format!(r#""minecraft": "{mc}""#));
        let exe = dir.join(name);
        comun::write(&exe, format!("#!/bin/sh\ncat <<'EOT'\n{api}\nEOT\n"));
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    comun::write(dir.join("research-lock.json"), "{}");
}

/// Imports both builds, and updates the instance from the first one to the second.
async fn updated_to(dir: &Path, new: &str, mc: &str) {
    for (tag, mc) in [(OLD, "26.3"), (new, mc)] {
        let folder = dir.join(tag);
        fake_build(&folder, mc);
        ok(dir, &["horizon", "import", folder.to_str().unwrap()]).await;
    }
    ok(dir, &["horizon", "create", "Rust", "--build", OLD]).await;

    let server = MockServer::start().await;
    let archive = "horizon-linux-x86_64.tar.gz";
    let assets: Vec<Value> = [archive, "SHA256SUMS", "SHA256SUMS.v2.sig"]
        .iter()
        .map(|n| json!({"name": n, "browser_download_url": format!("{}/{n}", server.uri())}))
        .collect();
    let (date, commit) = new["nightly-".len()..].rsplit_once('-').unwrap();
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "tag_name": "nightly", "name": format!("Nightly {date} · {commit}"),
            "published_at": "2026-12-24T00:00:00Z", "assets": assets,
        }])))
        .mount(&server)
        .await;
    let core = comun::abrir(&dir.join("data")).await;
    let url = format!("{}/releases", server.uri());
    core.update_settings(|s| s.horizon_releases_url = Some(url))
        .await
        .unwrap();
    drop(core);

    let r = ok(dir, &["horizon", "update", "rust"]).await;
    assert_eq!((&r["from"], &r["to"]), (&json!(OLD), &json!(new)));
    let i = ok(dir, &["instance", "show", "rust"]).await;
    assert_eq!(i["game"]["mc"], mc);
}

/// `backups`: how many there are in the end, with the one that the update made.
async fn goes_back(new: &str, mc: &str, backups: usize) {
    let dir = tempfile::tempdir().unwrap();
    updated_to(dir.path(), new, mc).await;
    let back = ["instance", "set", "rust", "loader-version", OLD];
    let (code, json) = run(dir.path(), &back).await;
    assert_eq!(code, 0, "{json}");
    let i = ok(dir.path(), &["instance", "show", "rust"]).await;
    assert_eq!(i["game"]["loader_version"], OLD);
    assert_eq!(i["game"]["mc"], "26.3");
    let list = ok(dir.path(), &["backup", "list", "rust"]).await;
    assert_eq!(list.as_array().unwrap().len(), backups, "{list}");
}

#[tokio::test]
async fn back_to_the_previous_build_of_the_same_minecraft() {
    goes_back("nightly-2026-12-24-abc1234", "26.3", 1).await;
}

/// Its Minecraft comes with it, and the worlds are copied first, like in any version change.
#[tokio::test]
async fn back_to_the_previous_build_of_an_older_minecraft() {
    goes_back("nightly-2026-12-24-abc1234", "26.4.1", 2).await;
}
