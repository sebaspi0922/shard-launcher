//! The doctor fixes that download from Modrinth make a backup first. Through the CLI
//! and through MCP: it is validated (network included) before backing up, at most one
//! backup comes out per call and, if something fails afterwards, the error carries its
//! id.

mod comun;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use comun::sha1_hex;
use serde_json::{Value, json};

/// A Fabric jar with only its `fabric.mod.json`.
fn jar(id: &str, depends: Value) -> Vec<u8> {
    let meta = json!({"schemaVersion": 1, "id": id, "version": "1.0.0", "depends": depends});
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(meta.to_string().as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

/// Leaves the response of `url` in the HTTP cache (as if it had been downloaded).
fn seed_http(data: &Path, url: &str, body: &Value) {
    use sha2::{Digest, Sha256};
    let entry = json!({
        "url": url, "etag": null, "last_modified": null,
        "fetched_at": 4_000_000_000u64, "body": body.to_string(),
    });
    let hash = hex::encode(Sha256::digest(url.as_bytes()));
    let dir = data.join("cache").join("http");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{}.json", &hash[..32])), entry.to_string()).unwrap();
}

/// Instance `humo` with a mod that needs `libx`, which is not there. With `resuelto`,
/// the cache already knows which version of `libx` to install (the doctor finds it
/// without a network) but does not download it: installing it fails once the backup is
/// done.
fn escenario(data: &Path, resuelto: bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json", "instance", "create", "Humo"])
        .args(["--mc", "1.21.1", "--loader", "fabric"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mods = data.join("instances/humo/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        mods.join("usa-libx.jar"),
        jar("usa-libx", json!({"libx": "*"})),
    )
    .unwrap();
    if !resuelto {
        return;
    }
    let libx = jar("libx", json!({}));
    let sha1 = sha1_hex(&libx);
    let candidates = data.join("cache/doctor-candidates");
    std::fs::create_dir_all(&candidates).unwrap();
    std::fs::write(candidates.join(format!("{sha1}.jar")), &libx).unwrap();
    seed_http(
        data,
        "https://api.modrinth.com/v2/project/libx/version?include_changelog=false\
         &loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D",
        &json!([{
            "id": "v1", "project_id": "PLIBX", "name": "libx 1.0.0",
            "version_number": "1.0.0", "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
            "files": [{"hashes": {"sha1": sha1}, "url": "https://cdn.modrinth.com/libx-1.0.0.jar",
                       "filename": "libx-1.0.0.jar", "primary": true, "size": libx.len()}],
            "dependencies": [],
        }]),
    );
}

/// Ids of the backups on disk.
fn backups(data: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(data.join("backups/humo")) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = dir
        .filter_map(|e| {
            let name = e.ok()?.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".zip").map(str::to_owned)
        })
        .collect();
    ids.sort();
    ids
}

/// The fix failed: without a network there is nothing to back up if it is not even
/// known what to install; if a backup was made, it is one and the error says which.
fn comprueba(data: &Path, resuelto: bool, body: &Value) {
    let hechos = backups(data);
    assert!(hechos.len() <= 1, "más de un backup: {hechos:?}\n{body}");
    if resuelto {
        assert_eq!(hechos.len(), 1, "no se hizo el backup: {body}");
        assert_eq!(body["backup"]["id"], json!(hechos[0]), "{body}");
    } else {
        assert!(
            hechos.is_empty(),
            "backup sin saber qué instalar: {hechos:?}\n{body}"
        );
        assert!(body.get("backup").is_none(), "{body}");
    }
}

fn cli(data: &Path, instance: &str) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args([
            "--offline",
            "--json",
            "doctor",
            instance,
            "--fix",
            "missing_dependency",
        ])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body: Value = serde_json::from_slice(&out.stdout).expect("JSON de error");
    assert_eq!(body["error"], "offline", "{body}");
    body
}

/// `apply_fix` over MCP (only the bare minimum of the protocol).
fn mcp(data: &Path) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(["--offline", "mcp"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |id: u64, method: &str, params: Value| {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "el servidor cerró"
            );
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == json!(id) {
                return msg["result"].clone();
            }
        }
    };
    call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    let r = call(
        2,
        "tools/call",
        json!({"name": "apply_fix",
               "arguments": {"instance": "humo", "diagnosis_id": "missing_dependency",
                             "confirm": true}}),
    );
    drop(stdin);
    let _ = child.wait();
    assert_eq!(r["isError"], true, "{r}");
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn cli_sin_saber_que_instalar_no_hace_backup() {
    let dir = tempfile::tempdir().unwrap();
    escenario(dir.path(), false);
    let body = cli(dir.path(), "humo");
    comprueba(dir.path(), false, &body);
}

#[test]
fn cli_si_falla_tras_el_backup_el_error_lleva_su_id() {
    let dir = tempfile::tempdir().unwrap();
    escenario(dir.path(), true);
    let body = cli(dir.path(), "humo");
    comprueba(dir.path(), true, &body);
}

/// The command that the error gives to go back can be copied, also when the instance was given
/// by a name with spaces.
#[test]
fn the_command_to_roll_back_a_fix_works_with_spaces_in_the_name() {
    let dir = tempfile::tempdir().unwrap();
    escenario(dir.path(), true);
    let file = dir.path().join("instances/humo/instance.json");
    let mut instance: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    instance["name"] = json!("Mi pack");
    std::fs::write(&file, instance.to_string()).unwrap();
    let body = cli(dir.path(), "Mi pack");
    let command = format!("`shard backup restore humo {}`", backups(dir.path())[0]);
    let warnings = body["warnings"].to_string();
    assert!(warnings.contains(&command), "{warnings}");
}

#[test]
fn mcp_sin_saber_que_instalar_no_hace_backup() {
    let dir = tempfile::tempdir().unwrap();
    escenario(dir.path(), false);
    let body = mcp(dir.path());
    comprueba(dir.path(), false, &body);
}

#[test]
fn mcp_si_falla_tras_el_backup_hay_uno_solo_y_el_error_lleva_su_id() {
    let dir = tempfile::tempdir().unwrap();
    escenario(dir.path(), true);
    let body = mcp(dir.path());
    comprueba(dir.path(), true, &body);
}
