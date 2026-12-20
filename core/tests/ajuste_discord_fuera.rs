//! The «Discord Rich Presence» setting did nothing and was removed: the CLI no longer
//! knows it and an old `settings.json` that carries it still loads.

mod comun;

use std::path::Path;
use std::process::{Command, Output};

use comun::abrir;

fn shard(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .arg("--offline")
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard")
}

fn texto(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn settings_show_ya_no_lista_discord() {
    let dir = tempfile::tempdir().unwrap();
    let out = shard(dir.path(), &["settings", "show"]);
    assert!(out.status.success(), "{}", texto(&out));
    let t = texto(&out);
    assert!(t.contains("check-updates"), "{t}");
    assert!(!t.to_lowercase().contains("discord"), "{t}");
}

#[test]
fn settings_set_discord_rpc_es_clave_desconocida() {
    let dir = tempfile::tempdir().unwrap();
    for valor in ["true", "false"] {
        let out = shard(dir.path(), &["settings", "set", "discord-rpc", valor]);
        assert_eq!(out.status.code(), Some(2), "{}", texto(&out));
        assert!(texto(&out).contains("discord-rpc"), "{}", texto(&out));
    }
    assert!(!dir.path().join("settings.json").exists());
}

#[tokio::test]
async fn un_settings_json_viejo_con_discord_rpc_carga_y_se_conserva() {
    let dir = tempfile::tempdir().unwrap();
    let ruta = dir.path().join("settings.json");
    std::fs::write(
        &ruta,
        r#"{"schema":1,"discord_rpc":false,"default_memory_mb":3000}"#,
    )
    .unwrap();
    let core = abrir(dir.path()).await;
    assert_eq!(core.settings().await.default_memory_mb, 3000);

    core.update_settings(|s| s.check_updates = false)
        .await
        .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&ruta).unwrap()).unwrap();
    assert_eq!(json["default_memory_mb"], 3000);
    assert_eq!(
        json["discord_rpc"], false,
        "el campo viejo se conserva tal cual"
    );
}
