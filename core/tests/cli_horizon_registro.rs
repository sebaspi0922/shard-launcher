//! `shard content search|versions|install|list|disable|remove` with the Horizon mod
//! registry, seen from the outside: `index.json` and the files are served by wiremock
//! (setting `horizon_mods_index_url`), with temporary data and `HOME`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use serde_json::{Value, json};
use sha2::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Run {
    code: i32,
    json: Value,
    stderr: String,
}

fn shard(dir: &Path, args: &[String]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(dir.join("datos"))
        .arg("--json")
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("HOME", dir.join("home"))
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard");
    Run {
        code: out.status.code().expect("código de salida"),
        json: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// `shard` in a separate thread: wiremock keeps answering in the runtime.
async fn run(dir: &Path, args: &[&str]) -> Run {
    let dir = dir.to_path_buf();
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    tokio::task::spawn_blocking(move || shard(&dir, &args))
        .await
        .unwrap()
}

fn hmod(id: &str, version: &str) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        zip.start_file("horizon-mod.toml", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(
            zip,
            "id = \"{id}\"\nname = \"Luces\"\nversion = \"{version}\"\napi = \"0.2\"\ncapabilities = [\"registries\"]\n"
        )
        .unwrap();
        zip.finish().unwrap();
    }
    buf.into_inner()
}

/// Registry with one mod and one native mod; returns the server and the `.hmod`.
async fn registro() -> (MockServer, Vec<u8>) {
    registro_con("Luces").await
}

/// Like `registro`, with `nombre` as the name of the mod `lights`.
async fn registro_con(nombre: &str) -> (MockServer, Vec<u8>) {
    let server = MockServer::start().await;
    let data = hmod("lights", "1.0.0");
    let file = |name: &str, data: &[u8]| {
        json!({
            "name": name, "url": format!("{}/files/{name}", server.uri()),
            "size": data.len(), "sha256": hex::encode(sha2::Sha256::digest(data)),
        })
    };
    let index = json!({
        "schema": 1,
        "projects": [
            {"id": "lights", "kind": "mod", "name": nombre, "summary": "Más luces.",
             "authors": ["Autor"], "downloads": 10, "versions": [
                {"version": "1.0.0", "published": "2026-11-09", "api": "0.2",
                 "capabilities": ["registries"], "game": "26.3", "file": file("lights.hmod", &data)}]},
            {"id": "native_lights", "kind": "native-mod", "name": "Luces nativas", "summary": "x",
             "versions": [{"version": "1.0.0", "api": "native-1/a/b", "game": "26.3",
                           "file": file("native_lights.hmod", &data)}]},
        ],
        "revoked": [],
    });
    Mock::given(method("GET"))
        .and(path("/index.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/lights.hmod"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.clone()))
        .mount(&server)
        .await;
    (server, data)
}

/// A Horizon instance (without a build: fallback content API) and the index setting,
/// written with the core before calling the CLI.
async fn preparar(dir: &Path, index_url: String) -> String {
    let core = Core::open(Options {
        data_dir: Some(dir.join("datos")),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap();
    let mut inst = core
        .create_instance(NewInstance {
            name: "Horizonte".into(),
            game: GameVersion {
                mc: "26.3".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    inst.game.loader = LoaderKind::Horizon;
    core.save_instance(&inst).await.unwrap();
    core.update_settings(|s| s.horizon_mods_index_url = Some(index_url))
        .await
        .unwrap();
    inst.id
}

fn ok(r: &Run) {
    assert_eq!(r.code, 0, "{}\n{}", r.stderr, r.json);
}

#[tokio::test(flavor = "multi_thread")]
async fn buscar_instalar_y_gestionar_un_mod_del_registro() {
    let (server, data) = registro().await;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let id = preparar(d, format!("{}/index.json", server.uri())).await;
    let game: PathBuf = d.join("datos/instances").join(&id).join("game");
    let id = id.as_str();

    // With --source horizon and no instance; the native one is not offered.
    let r = run(d, &["content", "search", "luces", "--source", "horizon"]).await;
    ok(&r);
    assert_eq!(r.json["total"], 1, "{}", r.json);
    assert_eq!(r.json["items"][0]["id"], "lights");
    assert_eq!(r.json["items"][0]["source"], "horizon");
    assert_eq!(r.json["items"][0]["kind"], "mod");
    // With a Horizon instance, the registry is the default source.
    let r = run(d, &["content", "search", "luces", "--instance", id]).await;
    ok(&r);
    assert_eq!(r.json["items"][0]["id"], "lights", "{}", r.json);
    let r = run(d, &["content", "versions", "lights", "--instance", id]).await;
    ok(&r);
    assert_eq!(r.json[0]["version_number"], "1.0.0", "{}", r.json);
    assert_eq!(r.json[0]["source"], "horizon");

    let r = run(d, &["content", "install", id, "native_lights"]).await;
    assert_eq!(r.json["error"], "invalid_input", "{}", r.json);
    assert!(!game.join("horizon-mods").exists());

    let r = run(d, &["content", "install", id, "lights", "--dry-run"]).await;
    ok(&r);
    assert_eq!(r.json["dry_run"], true);
    assert!(!game.join("horizon-mods").exists());

    let r = run(d, &["content", "install", id, "lights"]).await;
    ok(&r);
    assert_eq!(r.json["installed"][0]["file"], "lights.hmod", "{}", r.json);
    assert_eq!(
        std::fs::read(game.join("horizon-mods/lights.hmod")).unwrap(),
        data
    );
    assert_eq!(
        std::fs::read_to_string(game.join("horizon-mods.txt")).unwrap(),
        "mod.lights:true\n"
    );

    let r = run(d, &["content", "list", id]).await;
    ok(&r);
    let item = &r.json[0];
    assert_eq!(item["file"], "lights.hmod", "{}", r.json);
    assert_eq!(item["kind"], "mod");
    assert_eq!(item["source"], "horizon");
    assert_eq!(item["enabled"], true);

    let r = run(d, &["content", "updates", id]).await;
    ok(&r);
    assert_eq!(r.json, json!([]));

    let r = run(d, &["content", "disable", id, "lights.hmod"]).await;
    ok(&r);
    assert_eq!(r.json["enabled"], false);
    assert_eq!(
        std::fs::read_to_string(game.join("horizon-mods.txt")).unwrap(),
        ""
    );

    let r = run(d, &["content", "remove", id, "mod/lights.hmod"]).await;
    ok(&r);
    assert!(!game.join("horizon-mods/lights.hmod").exists());
    let r = run(d, &["content", "list", id]).await;
    assert_eq!(r.json, json!([]));
}

/// The registry's names are network text: in text mode `content install` and
/// `content list` print them without escape sequences (a hostile registry or mod author
/// cannot change the window title). The `--json` output keeps them, escaped.
#[tokio::test(flavor = "multi_thread")]
async fn en_texto_los_nombres_del_registro_no_llevan_escapes() {
    let (server, _) = registro_con("Luces\u{1b}]0;pwned\u{7}\u{9b}31m").await;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_path_buf();
    let id = preparar(&d, format!("{}/index.json", server.uri())).await;
    let texto = |args: Vec<String>| {
        let d = d.clone();
        tokio::task::spawn_blocking(move || {
            Command::new(env!("CARGO_BIN_EXE_shard"))
                .arg("--data-dir")
                .arg(d.join("datos"))
                .args(args)
                .env_remove("SHARD_DATA_DIR")
                .env("HOME", d.join("home"))
                .env("RUST_LOG", "off")
                .output()
                .expect("arranca shard")
        })
    };
    for orden in [["install", "lights"], ["list", ""]] {
        let args = ["content", orden[0], &id, orden[1]]
            .into_iter()
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect();
        let out = texto(args).await.unwrap();
        let stdout = String::from_utf8(out.stdout).expect("UTF-8");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(stdout.contains("Luces"), "{orden:?}: {stdout:?}");
        assert!(!stdout.contains("pwned"), "{orden:?}: {stdout:?}");
        assert!(
            !stdout.chars().any(|c| c.is_control() && c != '\n'),
            "{orden:?}: {stdout:?}"
        );
    }
}

/// An update that fails after the backup says how to go back with a command that can be
/// copied, also when the instance was given by a name with spaces.
#[tokio::test(flavor = "multi_thread")]
async fn the_command_to_roll_back_works_with_spaces_in_the_name() {
    let server = MockServer::start().await;
    let old = hmod("lights", "1.0.0");
    let version = |v: &str, name: &str| {
        json!({
            "version": v, "published": "2026-11-09", "api": "0.2",
            "capabilities": ["registries"], "game": "26.3",
            "file": {"name": name, "url": format!("{}/files/{name}", server.uri()),
                     "size": old.len(), "sha256": hex::encode(sha2::Sha256::digest(&old))},
        })
    };
    let index = json!({
        "schema": 1,
        "projects": [{"id": "lights", "kind": "mod", "name": "Luces", "summary": "x",
                      "versions": [version("2.0.0", "gone.hmod"), version("1.0.0", "lights.hmod")]}],
        "revoked": [],
    });
    Mock::given(method("GET"))
        .and(path("/index.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(&server)
        .await;
    // `gone.hmod` is not served: the update fails with the backup already made.
    Mock::given(method("GET"))
        .and(path("/files/lights.hmod"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(old.clone()))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let id = preparar(d, format!("{}/index.json", server.uri())).await;
    ok(&run(d, &["instance", "set", &id, "name", "Mi pack"]).await);
    ok(&run(
        d,
        &["content", "install", &id, "lights", "--version", "1.0.0"],
    )
    .await);

    let r = run(d, &["content", "updates", "Mi pack", "--apply"]).await;
    assert_ne!(r.code, 0, "{}", r.json);
    let backup = r.json["backup"]["id"].as_str().expect("a backup was made");
    let warnings = r.json["warnings"].to_string();
    assert!(
        warnings.contains(&format!("`shard backup restore {id} {backup}`")),
        "{warnings}"
    );
}

/// One tool call to `shard mcp`: whether it failed and its JSON.
fn mcp_tool(dir: &Path, name: &str, args: &Value) -> (bool, Value) {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(dir.join("datos"))
        .arg("mcp")
        .env_remove("SHARD_DATA_DIR")
        .env("HOME", dir.join("home"))
        .env("RUST_LOG", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("shard mcp starts");
    let mut stdin = child.stdin.take().unwrap();
    for msg in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                          "clientInfo": {"name": "test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"name": name, "arguments": args}}),
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    let answer = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap())
        .find(|m| m["id"] == 2)
        .expect("an answer");
    drop(stdin);
    child.wait().unwrap();
    let r = &answer["result"];
    let text = r["content"][0]["text"].as_str().expect("text");
    (
        r["isError"].as_bool().unwrap_or(false),
        serde_json::from_str(text).unwrap(),
    )
}

/// A data pack of the registry goes into the world given to the MCP's `install_content`, as
/// with `content install --world`.
#[tokio::test(flavor = "multi_thread")]
async fn install_content_over_mcp_puts_a_datapack_in_its_world() {
    let server = MockServer::start().await;
    let data = b"datapack".to_vec();
    let index = json!({"schema": 1, "revoked": [], "projects": [
        {"id": "dp", "kind": "datapack", "name": "Data pack", "summary": "x", "versions": [
            {"version": "1", "game": "26.3", "file": {
                "name": "dp.zip", "url": format!("{}/files/dp.zip", server.uri()),
                "size": data.len(), "sha256": hex::encode(sha2::Sha256::digest(&data))}}]}]});
    Mock::given(path("/index.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index))
        .mount(&server)
        .await;
    Mock::given(path("/files/dp.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let id = preparar(d, format!("{}/index.json", server.uri())).await;
    let game = d.join("datos/instances").join(&id).join("game");
    std::fs::create_dir_all(game.join("saves/My World")).unwrap();
    let args = json!({"instance": id, "projects": ["dp"], "world": "My World", "confirm": true});
    let data = d.to_path_buf();
    let call = tokio::task::spawn_blocking(move || mcp_tool(&data, "install_content", &args));
    let (err, out) = call.await.unwrap();
    assert!(!err, "{out}");
    assert!(game.join("saves/My World/datapacks/dp.zip").is_file());
}
