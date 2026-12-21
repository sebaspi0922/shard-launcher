//! `shard update` en cada canal contra un GitHub falso (`SHARD_UPDATE_RELEASES_URL` para la
//! lista de releases y `SHARD_UPDATE_URL` para `/releases/latest`), y el ajuste
//! `update-channel` que elige el de por defecto.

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
    // GitHub las lista por fecha: la beta primero; la 0.1.5 es `latest`.
    let releases = json!([
        {"tag_name": "v0.2.0-beta.2", "draft": false, "prerelease": true,
         "assets": [{"name": "latest.json", "browser_download_url": format!("{base}/beta/latest.json")}]},
        {"tag_name": "v0.3.0", "draft": true, "prerelease": false,
         "assets": [{"name": "latest.json", "browser_download_url": format!("{base}/borrador/latest.json")}]},
        {"tag_name": "v0.1.5", "draft": false, "prerelease": false,
         "assets": [{"name": "latest.json", "browser_download_url": format!("{base}/estable/latest.json")}]}
    ]);
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases))
        .mount(&server)
        .await;
    for (p, v) in [
        ("/beta/latest.json", "0.2.0-beta.2"),
        ("/estable/latest.json", "0.1.5"),
        ("/borrador/latest.json", "0.3.0"),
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
        // El ajuste empieza en estable.
        let s = json_of(&shard(&data, &["settings", "show"], &[]));
        assert_eq!(s["update_channel"], "stable");

        assert_eq!(
            update(&["--channel", "beta"], "0.1.5")["version"],
            "0.2.0-beta.2"
        );
        // Un borrador no se ofrece nunca, aunque su versión sea más alta.
        assert_eq!(update(&["--channel", "beta"], "0.2.0-beta.2"), Value::Null);

        // Sin --channel decide `update-channel`.
        json_of(&shard(
            &data,
            &["settings", "set", "update-channel", "beta"],
            &[],
        ));
        let s = json_of(&shard(&data, &["settings", "show"], &[]));
        assert_eq!(s["update_channel"], "beta");
        assert_eq!(update(&[], "0.1.5")["version"], "0.2.0-beta.2");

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
