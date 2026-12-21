//! `shard update` on each channel against a fake GitHub (`SHARD_UPDATE_RELEASES_URL` for the
//! list of releases), and the `update-channel` setting that chooses the default one.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn shard(data: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir")
        .arg(data)
        .arg("--json")
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env_remove("SHARD_UPDATE_URL")
        .env_remove("APPIMAGE")
        .env("RUST_LOG", "off");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("arranca shard")
}

fn json_of(out: &Output) -> Value {
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("JSON")
}

#[tokio::test(flavor = "multi_thread")]
async fn el_canal_beta_ve_las_prereleases_y_el_estable_no() {
    let server = MockServer::start().await;
    let base = server.uri();
    let manifest = |v: &str| {
        ResponseTemplate::new(200).set_body_json(json!({"schema": 1, "version": v, "files": {}}))
    };
    // Versions above any real one: the updater never offers what does not exceed this
    // program's own version, whatever `--current` says.
    // GitHub lists by date: the beta is first, the stable one is `latest`.
    let releases = json!([
        {"tag_name": "v9.0.0-beta.2", "draft": false, "prerelease": true,
         "assets": [{"name": "latest.json", "browser_download_url": format!("{base}/beta/latest.json")}]},
        {"tag_name": "v9.1.0", "draft": true, "prerelease": false,
         "assets": [{"name": "latest.json", "browser_download_url": format!("{base}/borrador/latest.json")}]},
        {"tag_name": "v8.0.0", "draft": false, "prerelease": false,
         "assets": [{"name": "latest.json", "browser_download_url": format!("{base}/estable/latest.json")}]}
    ]);
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases))
        .mount(&server)
        .await;
    for (p, v) in [
        ("/beta/latest.json", "9.0.0-beta.2"),
        ("/estable/latest.json", "8.0.0"),
        ("/borrador/latest.json", "9.1.0"),
    ] {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(manifest(v))
            .mount(&server)
            .await;
    }
    let lista = format!("{base}/releases");
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_owned();
    tokio::task::spawn_blocking(move || {
        let env = [("SHARD_UPDATE_RELEASES_URL", lista.as_str())];
        let update = |extra: &[&str], current: &str| {
            let mut args = vec!["update", "--current", current];
            args.extend_from_slice(extra);
            json_of(&shard(&data, &args, &env))
        };
        // The setting starts on stable.
        let s = json_of(&shard(&data, &["settings", "show"], &[]));
        assert_eq!(s["update_channel"], "stable");

        assert_eq!(
            update(&["--channel", "beta"], "8.0.0")["version"],
            "9.0.0-beta.2"
        );
        // A draft is never offered, even with a higher version.
        assert_eq!(update(&["--channel", "beta"], "9.0.0-beta.2"), Value::Null);

        // `update-channel` decides when --channel is not given.
        json_of(&shard(
            &data,
            &["settings", "set", "update-channel", "beta"],
            &[],
        ));
        let s = json_of(&shard(&data, &["settings", "show"], &[]));
        assert_eq!(s["update_channel"], "beta");
        assert_eq!(update(&[], "8.0.0")["version"], "9.0.0-beta.2");

        let mal = shard(&data, &["update", "--channel", "nightly"], &env);
        assert_ne!(mal.status.code(), Some(0));
        let mal = shard(
            &data,
            &["settings", "set", "update-channel", "nightly"],
            &[],
        );
        assert_ne!(mal.status.code(), Some(0));
    })
    .await
    .unwrap();
}
