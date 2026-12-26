//! Smoke test of `shard mcp`: JSON-RPC over stdio as an MCP client speaks it.

mod comun;

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use comun::sha1_hex;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use serde_json::{Value, json};

struct Client {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Client {
    fn start(data: &std::path::Path) -> Self {
        Self::start_with(data, &[])
    }

    /// Like `start`, with more environment variables.
    fn start_with(data: &std::path::Path, env: &[(&str, &std::path::Path)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(data)
            .args(["--offline", "mcp"])
            .env_remove("SHARD_DATA_DIR")
            .envs(env.iter().copied())
            .env("RUST_LOG", "off")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("arranca shard mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Client {
            child,
            stdin: Some(stdin),
            stdout,
        }
    }

    fn send(&mut self, msg: Value) {
        let stdin = self.stdin.as_mut().expect("stdin abierto");
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    }

    /// Sends a request and returns its `result` (skips notifications).
    fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "el servidor cerró"
            );
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg["id"] == json!(id) {
                assert!(msg.get("error").is_none(), "{method}: {msg}");
                return msg["result"].clone();
            }
        }
    }

    fn tool(&mut self, id: u64, name: &str, args: Value) -> (bool, Value) {
        let r = self.call(id, "tools/call", json!({"name": name, "arguments": args}));
        let text = r["content"][0]["text"].as_str().expect("texto").to_owned();
        (
            r["isError"].as_bool().unwrap_or(false),
            serde_json::from_str(&text).unwrap(),
        )
    }
}

#[test]
fn initialize_tools_list_y_llamadas() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());

    let init = c.call(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prueba", "version": "0"},
        }),
    );
    assert!(init["capabilities"]["tools"].is_object(), "{init}");
    assert!(init["capabilities"]["resources"].is_object(), "{init}");
    assert!(init["instructions"].as_str().unwrap().contains("SKILL.md"));
    // It introduces itself as Shard, not with rmcp's default name.
    assert_eq!(init["serverInfo"]["name"], "shard", "{init}");
    assert_eq!(init["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = c.call(2, "tools/list", json!({}))["tools"].clone();
    let tools = tools.as_array().unwrap();
    // The exact list: a new tool (or one that disappears) has to show up here.
    let mut nombres: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    nombres.sort_unstable();
    assert_eq!(
        nombres,
        [
            "apply_fix",
            "check_updates",
            "create_backup",
            "create_instance",
            "diagnose",
            "engines_status",
            "find_command",
            "import_content",
            "install_content",
            "install_engine",
            "install_modpack",
            "instance_details",
            "lan_link",
            "lan_setup",
            "launch_instance",
            "list_instances",
            "read_logs",
            "remove_content",
            "restore_backup",
            "run_command",
            "search_content",
            "set_content_enabled",
            "stop_instance",
            "update_content",
        ]
    );
    let get = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("falta {name}"))
    };
    // The read ones say so; the ones that change an instance do too.
    for name in [
        "list_instances",
        "instance_details",
        "search_content",
        "check_updates",
        "engines_status",
        "read_logs",
        "find_command",
        "lan_link",
    ] {
        assert_eq!(get(name)["annotations"]["readOnlyHint"], true, "{name}");
    }
    for name in [
        "install_content",
        "update_content",
        "set_content_enabled",
        "remove_content",
        "apply_fix",
        "restore_backup",
        // Restores a half-done bisection: re-enables mods and overwrites config/.
        "diagnose",
        // On Bedrock it replaces a pack with the same uuid.
        "import_content",
        // Closes the game: unsaved progress is lost.
        "stop_instance",
        // Can move a Vanilla instance to Fabric.
        "lan_setup",
        // The worst case of the catalog commands.
        "run_command",
    ] {
        assert_eq!(get(name)["annotations"]["destructiveHint"], true, "{name}");
        assert_eq!(get(name)["annotations"]["readOnlyHint"], false, "{name}");
    }
    assert!(get("install_content")["inputSchema"]["properties"]["dry_run"].is_object());

    // Read: with no instances, empty list.
    let (err, list) = c.tool(3, "list_instances", json!({}));
    assert!(!err);
    assert_eq!(list, json!([]));

    // Additive write (offline: it creates with a warning) and detail read.
    let (err, inst) = c.tool(
        4,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err, "{inst}");
    assert_eq!(inst["id"], "humo");
    // Without network the version cannot be checked: the warning, in English like all the MCP.
    for w in inst["warnings"].as_array().unwrap() {
        let w = w.as_str().unwrap();
        assert!(
            w.starts_with("could not check") || w.starts_with("Minecraft 1.21.1 is not"),
            "{w}"
        );
    }
    let (err, details) = c.tool(5, "instance_details", json!({"instance": "humo"}));
    assert!(!err);
    assert_eq!(details["content"], json!([]));

    // Bedrock: the engines (what `bedrock_engines` gave), and an instance without `mc`.
    let (err, engines) = c.tool(30, "engines_status", json!({"edition": "bedrock"}));
    assert!(!err, "{engines}");
    assert_eq!(engines.as_array().unwrap().len(), 4);
    // With `engine`, the versions it lets you choose: the Store lets you choose none.
    let (err, versiones) = c.tool(40, "engines_status", json!({"engine": "windows_store"}));
    assert!(!err, "{versiones}");
    assert_eq!(versiones, json!([]));
    let (err, choque) = c.tool(
        41,
        "engines_status",
        json!({"edition": "horizon", "engine": "windows_store"}),
    );
    assert!(err);
    assert_eq!(choque["error"], "invalid_input");
    let (err, inst) = c.tool(
        31,
        "create_instance",
        json!({"name": "Roca", "bedrock": "windows_store"}),
    );
    assert!(!err, "{inst}");
    assert_eq!(inst["game"]["loader"], "bedrock");
    // The record of a Bedrock instance comes out even if its content cannot be read (here, the
    // Store on a non-Windows system): empty and with the reason.
    let (err, roca) = c.tool(42, "instance_details", json!({"instance": inst["id"]}));
    assert!(!err, "{roca}");
    assert!(roca["content"].is_array(), "{roca}");
    if !cfg!(windows) {
        assert_eq!(roca["content"], json!([]));
        assert_eq!(roca["content_error"]["error"], "invalid_input", "{roca}");
    }
    let (err, _) = c.tool(32, "create_instance", json!({"name": "Sin mc"}));
    assert!(err);

    // Editions: the `edition` field, the filter and creation by edition.
    assert_eq!(inst["edition"], "bedrock");
    let (err, todos) = c.tool(60, "engines_status", json!({}));
    assert!(!err, "{todos}");
    assert!(
        todos
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == "horizon")
    );
    let (err, solo) = c.tool(61, "engines_status", json!({"edition": "bedrock"}));
    assert!(!err, "{solo}");
    assert!(
        solo.as_array()
            .unwrap()
            .iter()
            .all(|e| e["edition"] == "bedrock")
    );
    let (err, _) = c.tool(62, "install_engine", json!({"engine": "windows_store"}));
    assert!(err);
    let (err, java) = c.tool(33, "list_instances", json!({"edition": "java"}));
    assert!(!err, "{java}");
    let ids: Vec<_> = java
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].clone())
        .collect();
    assert_eq!(ids, [json!("humo")]);
    assert_eq!(java[0]["edition"], "java");
    let (err, horizon) = c.tool(34, "list_instances", json!({"edition": "horizon"}));
    assert!(!err);
    assert_eq!(horizon, json!([]));
    let (err, _) = c.tool(35, "list_instances", json!({"edition": "pocket"}));
    assert!(err);
    let (err, motor) = c.tool(
        36,
        "create_instance",
        json!({"name": "Cantera", "edition": "bedrock", "engine": "windows_store"}),
    );
    assert!(!err, "{motor}");
    assert_eq!(motor["edition"], "bedrock");
    assert_eq!(motor["game"]["loader_version"], "windows_store");
    let (err, por_defecto) = c.tool(
        37,
        "create_instance",
        json!({"name": "Mina", "edition": "bedrock"}),
    );
    // On a system with no engine of its own there is no default one: that error is valid.
    assert_eq!(
        err,
        por_defecto["error"] == "invalid_input",
        "{por_defecto}"
    );
    let (err, choque) = c.tool(
        38,
        "create_instance",
        json!({"name": "Roto", "edition": "bedrock", "mc": "1.21.1"}),
    );
    assert!(err);
    assert_eq!(choque["error"], "invalid_input");
    // Launching with no instance of that edition: clear error, without opening anything.
    let (err, nada) = c.tool(39, "launch_instance", json!({"edition": "horizon"}));
    assert!(err);
    assert_eq!(nada["error"], "instance_not_found");

    // Write on an existing instance: backup first, and it can be undone.
    let mods = dir.path().join("instances/humo/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("estorbo.jar"), b"jar").unwrap();
    let (err, off) = c.tool(
        10,
        "set_content_enabled",
        json!({"instance": "humo", "file": "estorbo.jar", "enabled": false}),
    );
    assert!(!err, "{off}");
    let first = off["backup"]["id"]
        .as_str()
        .expect("backup previo")
        .to_owned();
    assert_eq!(off["backup"]["label"], "before disabling estorbo.jar");
    assert!(mods.join("estorbo.jar.disabled").is_file());
    assert!(!mods.join("estorbo.jar").exists());

    let (err, back) = c.tool(
        11,
        "restore_backup",
        json!({"confirm": true, "instance": "humo", "backup_id": first}),
    );
    assert!(!err, "{back}");
    assert_ne!(
        back["backup"]["id"],
        json!(first),
        "guarda el estado actual antes"
    );
    assert_eq!(
        back["backup"]["label"],
        json!(format!("before restoring {first}"))
    );
    assert!(mods.join("estorbo.jar").is_file());
    let (_, details) = c.tool(12, "instance_details", json!({"instance": "humo"}));
    assert_eq!(details["backups"].as_array().unwrap().len(), 2);

    // A call that changes nothing does not leave another backup (they are zips of the whole
    // instance and manual ones do not rotate).
    let (err, _) = c.tool(
        13,
        "set_content_enabled",
        json!({"instance": "humo", "file": "noexiste.jar", "enabled": false}),
    );
    assert!(err);
    let (err, same) = c.tool(
        14,
        "set_content_enabled",
        json!({"instance": "humo", "file": "estorbo.jar", "enabled": true}),
    );
    assert!(!err, "{same}");
    assert_eq!(same["backup"], Value::Null);
    let (err, _) = c.tool(
        15,
        "restore_backup",
        json!({"confirm": true, "instance": "humo", "backup_id": "backup-1"}),
    );
    assert!(err);
    let (_, details) = c.tool(16, "instance_details", json!({"instance": "humo"}));
    assert_eq!(details["backups"].as_array().unwrap().len(), 2);

    // A manual backup: it shows in the detail and `restore_backup` goes back to it.
    let (err, manual) = c.tool(
        17,
        "create_backup",
        json!({"instance": "humo", "label": "before editing options.txt"}),
    );
    assert!(!err, "{manual}");
    assert_eq!(manual["label"], "before editing options.txt");
    assert_eq!(manual["automatic"], false);
    let (_, details) = c.tool(18, "instance_details", json!({"instance": "humo"}));
    let ids: Vec<_> = details["backups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].clone())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.contains(&manual["id"]), "{details}");
    let (err, back) = c.tool(
        19,
        "restore_backup",
        json!({"confirm": true, "instance": "humo", "backup_id": manual["id"]}),
    );
    assert!(!err, "{back}");
    let (err, _) = c.tool(20, "create_backup", json!({"instance": "nada"}));
    assert!(err);

    // A core error comes back as a result with isError and the same JSON as the CLI.
    let (err, body) = c.tool(6, "diagnose", json!({"instance": "nada"}));
    assert!(err);
    assert_eq!(body["error"], "instance_not_found");
    assert_eq!(body["detail"], body["message"], "{body}");
    assert!(body.get("cause").is_none(), "{body}");

    // The skill, as a resource.
    let res = c.call(7, "resources/list", json!({}));
    assert_eq!(res["resources"][0]["uri"], "shard://skill/SKILL.md");
    let read = c.call(
        8,
        "resources/read",
        json!({"uri": "shard://skill/SKILL.md"}),
    );
    assert!(
        read["contents"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("---\nname: shard")
    );

    drop(c.stdin.take());
    let status = c.child.wait().unwrap();
    assert!(status.success(), "{status}");
}

/// Letters that give away a Spanish text: what the AI reads in the MCP is in English.
const NO_INGLES: [char; 19] = [
    'á', 'é', 'í', 'ó', 'ú', 'Á', 'É', 'Í', 'Ó', 'Ú', 'ñ', 'Ñ', 'ü', 'Ü', '¿', '¡', '«', '»', '…',
];

/// Walks a whole JSON schema: every property (also nested ones and those of `items` or
/// `$defs`) must have `description`, and no text carries letters from `NO_INGLES`. It notes
/// each failure, with its path, in `fallos`.
fn revisar_esquema(ruta: &str, v: &Value, fallos: &mut Vec<String>) {
    match v {
        Value::String(t) => {
            if t.chars().any(|c| NO_INGLES.contains(&c)) {
                fallos.push(format!("{ruta}: no está en inglés: {t:?}"));
            }
        }
        Value::Array(xs) => {
            for (i, x) in xs.iter().enumerate() {
                revisar_esquema(&format!("{ruta}[{i}]"), x, fallos);
            }
        }
        Value::Object(o) => {
            if let Some(Value::Object(props)) = o.get("properties") {
                for (nombre, p) in props {
                    let ok = p["description"]
                        .as_str()
                        .is_some_and(|d| d.trim().len() >= 10);
                    if !ok {
                        fallos.push(format!("{ruta}.{nombre}: sin description"));
                    }
                }
            }
            for (k, x) in o {
                revisar_esquema(&format!("{ruta}.{k}"), x, fallos);
            }
        }
        _ => {}
    }
}

/// What an agent reads from each tool is enough to choose it and call it well (Glama's TDQS
/// rubric): a real description (not the name, at least ~80 characters), every parameter
/// described, the four annotations explicit and a title. And everything in English: the
/// descriptions, the whole schema, the `instructions` of initialize and the resources.
#[test]
fn cada_herramienta_se_describe_entera_y_en_ingles() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    let init = c.call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let mut fallos = Vec::new();
    revisar_esquema("instructions", &init["instructions"], &mut fallos);

    let tools = c.call(2, "tools/list", json!({}))["tools"].clone();
    for t in tools.as_array().unwrap() {
        let nombre = t["name"].as_str().unwrap();
        let descripcion = t["description"].as_str().unwrap_or("");
        if descripcion.trim() == nombre || descripcion.trim().len() < 80 {
            fallos.push(format!("{nombre}: descripción corta o igual al nombre"));
        }
        if t["title"].as_str().is_none_or(|x| x.trim().is_empty()) {
            fallos.push(format!("{nombre}: sin title"));
        }
        for hint in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            if !t["annotations"][hint].is_boolean() {
                fallos.push(format!("{nombre}: falta annotations.{hint}"));
            }
        }
        revisar_esquema(nombre, t, &mut fallos);
    }

    let recursos = c.call(3, "resources/list", json!({}))["resources"].clone();
    for r in recursos.as_array().unwrap() {
        let uri = r["uri"].as_str().unwrap();
        for campo in ["name", "title", "description"] {
            if r[campo].as_str().is_none_or(|x| x.trim().is_empty()) {
                fallos.push(format!("{uri}: sin {campo}"));
            }
        }
        let datos =
            json!({"name": r["name"], "title": r["title"], "description": r["description"]});
        revisar_esquema(uri, &datos, &mut fallos);
        // And its text, which is the first thing the `instructions` say to read.
        let leido = c.call(4, "resources/read", json!({"uri": uri}));
        revisar_esquema(uri, &leido["contents"][0]["text"], &mut fallos);
    }
    assert!(fallos.is_empty(), "{}", fallos.join("\n"));
}

/// If the client closes with a tool running, the server finishes it before exiting. rmcp
/// waits only 5 s, so a longer operation is needed: the backup of 60 MB of random data takes
/// ~9 s in debug. On a faster machine it does not reproduce the failure; because it is slow
/// it stays out of the normal batch. The schema's `enum`s are a guide for the agent, not a
/// filter: the server keeps accepting what it accepted before (uppercase in loaders and
/// engines, the `bedrock` alias, which no longer appears in the schema).
#[test]
fn el_esquema_no_quita_valores_que_se_aceptaban() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    c.call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let tools = c.call(2, "tools/list", json!({}))["tools"].clone();
    let crear = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "create_instance")
        .unwrap();
    assert!(
        crear["inputSchema"]["properties"].get("bedrock").is_none(),
        "{crear}"
    );

    let (err, java) = c.tool(
        3,
        "create_instance",
        json!({"name": "Mayus", "mc": "1.21.1", "loader": "Fabric"}),
    );
    assert!(!err, "{java}");
    assert_eq!(java["game"]["loader"], "fabric");
    let (err, roca) = c.tool(
        4,
        "create_instance",
        json!({"name": "Alias", "bedrock": "WINDOWS_STORE"}),
    );
    assert!(!err, "{roca}");
    assert_eq!(roca["edition"], "bedrock");
    assert_eq!(roca["game"]["loader_version"], "windows_store");
    let (err, versiones) = c.tool(5, "engines_status", json!({"engine": "Windows_Store"}));
    assert!(!err, "{versiones}");
    assert_eq!(versiones, json!([]));
}

#[test]
#[ignore = "lento (~10 s): cargo test -p lcore --test mcp -- --ignored"]
fn cierre_del_cliente_no_corta_una_operacion_larga() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    c.call(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prueba", "version": "0"},
        }),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (err, _) = c.tool(
        2,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err);
    let mods = dir.path().join("instances/humo/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("a.jar"), b"jar").unwrap();
    let big: Vec<u8> = std::iter::repeat_with(|| fastrand::u8(..))
        .take(60_000_000)
        .collect();
    std::fs::write(mods.join("grande.jar"), big).unwrap();

    c.send(json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "set_content_enabled",
                   "arguments": {"instance": "humo", "file": "a.jar", "enabled": false}},
    }));
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(c.stdin.take());
    let status = c.child.wait().unwrap();
    assert!(status.success(), "{status}");
    assert!(mods.join("a.jar.disabled").is_file(), "se cortó a medias");
    assert!(dir.path().join("backups/humo/backups.json").is_file());
}

/// If the operation fails after the backup, the error carries the backup so that it is
/// possible to go back.
#[test]
fn error_tras_el_backup_devuelve_su_id() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    c.call(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prueba", "version": "0"},
        }),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (err, _) = c.tool(
        2,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err);
    let mods = dir.path().join("instances/humo/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("a.jar"), b"jar").unwrap();
    let (err, off) = c.tool(
        3,
        "set_content_enabled",
        json!({"instance": "humo", "file": "a.jar", "enabled": false}),
    );
    assert!(!err, "{off}");
    let first = off["backup"]["id"].as_str().unwrap().to_owned();
    // The bytes of a mod in the zip are spoiled: the restore starts, makes its safety copy
    // and fails while extracting. (A zip that cannot be read fails before the copy.)
    spoil_a_mod(&dir.path().join(format!("backups/humo/{first}.zip")));

    let (err, body) = c.tool(
        4,
        "restore_backup",
        json!({"confirm": true, "instance": "humo", "backup_id": first}),
    );
    assert!(err, "{body}");
    let backup = body["backup"]["id"].as_str().expect("backup en el error");
    assert_ne!(backup, first);
    let (_, details) = c.tool(5, "instance_details", json!({"instance": "humo"}));
    assert!(
        details["backups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == backup),
        "{details}"
    );
}

/// Restoring an automatic backup through the MCP with the copy limit full: the previous
/// copy enters the retention (it is automatic) but does not prune the backup being restored,
/// which stays in the list.
#[test]
fn restaurar_un_automatico_con_el_tope_lleno_no_lo_pierde() {
    use lcore::backup::BackupRequest;
    use lcore::instance::BackupSettings;
    use lcore::{Core, Options};

    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    c.call(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prueba", "version": "0"},
        }),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (err, _) = c.tool(
        2,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err);
    let juego = dir.path().join("instances/humo/game");
    std::fs::create_dir_all(&juego).unwrap();

    // Two automatic ones with a limit of 2, made from the core (the MCP only creates manual
    // ones).
    let rt = tokio::runtime::Runtime::new().unwrap();
    let core = rt
        .block_on(Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            offline: true,
            ..Options::default()
        }))
        .unwrap();
    rt.block_on(core.update_backup_settings(
        "humo",
        BackupSettings {
            auto: true,
            interval_hours: None,
            max_count: Some(2),
            extra: Default::default(),
        },
    ))
    .unwrap();
    let mut autos = Vec::new();
    for n in 0..2 {
        std::fs::write(juego.join("options.txt"), format!("v{n}")).unwrap();
        let b = rt
            .block_on(core.create_backup(
                "humo",
                BackupRequest {
                    label: Some(format!("auto {n}")),
                    pinned: false,
                    automatic: true,
                },
            ))
            .unwrap();
        autos.push(b.id);
    }
    std::fs::write(juego.join("options.txt"), "actual").unwrap();

    let (err, body) = c.tool(
        3,
        "restore_backup",
        json!({"confirm": true, "instance": "humo", "backup_id": autos[0]}),
    );
    assert!(!err, "{body}");
    assert_eq!(
        std::fs::read_to_string(juego.join("options.txt")).unwrap(),
        "v0"
    );
    let previa = body["backup"]["id"].as_str().expect("copia previa");
    let ids: Vec<String> = rt
        .block_on(core.list_backups("humo"))
        .unwrap()
        .into_iter()
        .map(|b| b.id)
        .collect();
    assert!(ids.contains(&autos[0]), "{ids:?}");
    assert!(ids.contains(&previa.to_owned()), "{ids:?}");
    assert_eq!(ids.len(), 2, "{ids:?}");
}

/// Leaves in the HTTP cache the response of `url` (as if it had been downloaded).
/// Spoils the bytes of the first file under `game/mods/` in a backup zip and keeps its names
/// readable, so a restore gets past every check and fails while extracting.
fn spoil_a_mod(zip_path: &std::path::Path) {
    let (start, len) = {
        let mut z = zip::ZipArchive::new(std::fs::File::open(zip_path).unwrap()).unwrap();
        let name = (0..z.len())
            .map(|i| z.by_index_raw(i).unwrap().name().unwrap().into_owned())
            .find(|n| n.starts_with("game/mods/") && !n.ends_with('/'))
            .expect("a mod in the backup");
        let entry = z.by_name(&name).unwrap();
        (
            entry.data_start().unwrap() as usize,
            entry.compressed_size() as usize,
        )
    };
    let mut bytes = std::fs::read(zip_path).unwrap();
    for b in &mut bytes[start..start + len] {
        *b ^= 0xff;
    }
    std::fs::write(zip_path, bytes).unwrap();
}

fn seed_http(data: &std::path::Path, url: &str, body: &Value) {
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

/// The three test mods: (slug, project id, file).
const MODS_DE_PRUEBA: [(&str, &str, &str); 3] = [
    ("sodium", "AANobbMI", "sodium.jar"),
    ("lithium", "gvQqBUqZ", "lithium.jar"),
    ("iris", "YL57xq9U", "iris.jar"),
];

/// The jar of a test mod.
fn jar_de(slug: &str) -> Vec<u8> {
    format!("jar de {slug}").into_bytes()
}

/// Leaves in the cache the Modrinth project (by slug and by id) and its only version for
/// Minecraft 1.21.1 with Fabric. The jar download is in no cache: without network it only
/// works if the jar is already on disk.
fn sembrar_mod(data: &std::path::Path, (slug, id, archivo): (&str, &str, &str)) {
    let api = "https://api.modrinth.com/v2";
    let jar = jar_de(slug);
    let proyecto = json!({"id": id, "slug": slug, "project_type": "mod", "title": slug});
    seed_http(data, &format!("{api}/project/{slug}"), &proyecto);
    seed_http(data, &format!("{api}/project/{id}"), &proyecto);
    seed_http(
        data,
        &format!(
            "{api}/project/{id}/version?include_changelog=false\
             &loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D"
        ),
        &json!([{
            "id": format!("v-{slug}"), "project_id": id, "name": slug,
            "version_number": "1.0.0", "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
            "files": [{"hashes": {"sha1": sha1_hex(&jar)},
                       "url": format!("https://cdn.modrinth.com/{archivo}"),
                       "filename": archivo, "primary": true, "size": jar.len()}],
            "dependencies": [],
        }]),
    );
}

/// With the mod already on disk, identical, `install_content` really registers it (without
/// a backup): it does not return the test plan as if it had been requested.
#[test]
fn install_de_un_mod_ya_presente_lo_registra() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let jar = b"jar de sodium".to_vec();
    let sha1 = sha1_hex(&jar);
    let mut c = Client::start(data);
    c.call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (err, inst) = c.tool(
        2,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err, "{inst}");
    let mods = data.join("instances/humo/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("sodium.jar"), &jar).unwrap();
    let api = "https://api.modrinth.com/v2";
    seed_http(
        data,
        &format!("{api}/project/sodium"),
        &json!({"id": "AANobbMI", "slug": "sodium", "project_type": "mod", "title": "Sodium"}),
    );
    seed_http(
        data,
        &format!(
            "{api}/project/AANobbMI/version?include_changelog=false\
             &loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D"
        ),
        &json!([{
            "id": "v1", "project_id": "AANobbMI", "name": "Sodium 0.6",
            "version_number": "0.6.0", "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
            "files": [{"hashes": {"sha1": sha1}, "url": "https://cdn.modrinth.com/sodium.jar",
                       "filename": "sodium.jar", "primary": true, "size": jar.len()}],
            "dependencies": [],
        }]),
    );

    let (err, out) = c.tool(
        3,
        "install_content",
        json!({"instance": "humo", "projects": ["sodium"], "dry_run": false, "confirm": true}),
    );
    assert!(!err, "{out}");
    assert_eq!(out["dry_run"], false, "{out}");
    assert_eq!(out["installed"][0]["already_present"], true, "{out}");
    // With no changes on disk a backup is not needed.
    assert_eq!(out["backup"], Value::Null, "{out}");
    // It stays registered: `update_content` already sees it.
    let content = std::fs::read_to_string(data.join("instances/humo/content.json")).unwrap();
    assert!(content.contains("sodium.jar"), "{content}");
}

/// A datapack goes to the world that `world` names: search_content offers it for install_content.
#[test]
fn install_content_puts_a_datapack_in_its_world() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let mut c = Client::start(data);
    c.call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (err, inst) = c.tool(
        2,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err, "{inst}");
    std::fs::create_dir_all(data.join("instances/humo/game/saves/Mundo")).unwrap();
    let api = "https://api.modrinth.com/v2";
    let project = json!({"id": "DP", "slug": "villages", "project_type": "datapack",
                         "title": "Villages"});
    let versions = json!([{
        "id": "v1", "project_id": "DP", "name": "Villages 1.0", "version_number": "1.0.0",
        "game_versions": ["1.21.1"], "loaders": ["datapack"], "version_type": "release",
        "date_published": "2026-01-01T00:00:00Z",
        "files": [{"hashes": {"sha1": sha1_hex(b"zip")},
                   "url": "https://cdn.modrinth.com/villages.zip",
                   "filename": "villages.zip", "primary": true, "size": 3}],
        "dependencies": [],
    }]);
    for id in ["villages", "DP"] {
        seed_http(data, &format!("{api}/project/{id}"), &project);
    }
    // With and without the loader «datapack» in the query.
    for loaders in ["", "&loaders=%5B%22datapack%22%5D"] {
        seed_http(
            data,
            &format!(
                "{api}/project/DP/version?include_changelog=false{loaders}\
                 &game_versions=%5B%221.21.1%22%5D"
            ),
            &versions,
        );
    }
    let (err, plan) = c.tool(
        3,
        "install_content",
        json!({"instance": "humo", "projects": ["villages"], "world": "Mundo", "dry_run": true}),
    );
    assert!(!err, "{plan}");
    assert_eq!(plan["installed"][0]["kind"], "datapack", "{plan}");
    assert_eq!(plan["installed"][0]["file"], "Mundo/villages.zip", "{plan}");
}

// --- Propiedades ---------------------------------------------------------------------------

/// Each case launches a server: fixed seed (deterministic CI) and few cases.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 128,
        ..Config::default()
    }
}

/// An already initialized server that is closed when dropped, even if the test fails.
struct Servidor {
    c: Client,
    siguiente: u64,
}

impl Servidor {
    fn nuevo(data: &std::path::Path) -> Self {
        Self::con_entorno(data, &[])
    }

    fn con_entorno(data: &std::path::Path, env: &[(&str, &std::path::Path)]) -> Self {
        let mut c = Client::start_with(data, env);
        c.call(
            1,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "prueba", "version": "0"}}),
        );
        c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        Servidor { c, siguiente: 100 }
    }

    fn herramienta(&mut self, name: &str, args: Value) -> (bool, Value) {
        self.siguiente += 1;
        self.c.tool(self.siguiente, name, args)
    }

    /// Crea la instancia `humo` y devuelve su carpeta `mods/`.
    fn con_humo(data: &std::path::Path) -> (Self, std::path::PathBuf) {
        Self::con_humo_de(data, "vanilla")
    }

    fn con_humo_de(data: &std::path::Path, loader: &str) -> (Self, std::path::PathBuf) {
        let mut s = Self::nuevo(data);
        let (err, inst) = s.herramienta(
            "create_instance",
            json!({"name": "Humo", "mc": "1.21.1", "loader": loader}),
        );
        assert!(!err, "{inst}");
        let mods = data.join("instances/humo/game/mods");
        std::fs::create_dir_all(&mods).unwrap();
        (s, mods)
    }

    fn detalle(&mut self) -> Value {
        let (err, d) = self.herramienta("instance_details", json!({"instance": "humo"}));
        assert!(!err, "{d}");
        d
    }

    /// Ids of the backups of an instance (by its id, not only `humo`).
    fn c_backups(&mut self, instance: &str) -> Vec<String> {
        let (err, d) = self.herramienta("instance_details", json!({"instance": instance}));
        assert!(!err, "{d}");
        d["backups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn backups(&mut self) -> Vec<String> {
        let d = self.detalle();
        d["backups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// `(file, active)` of what is installed.
    fn contenido(&mut self) -> Vec<(String, bool)> {
        let d = self.detalle();
        d["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["file"].as_str().unwrap().to_owned(),
                    c["enabled"].as_bool().unwrap(),
                )
            })
            .collect()
    }
}

impl Drop for Servidor {
    fn drop(&mut self) {
        let _ = self.c.child.kill();
        let _ = self.c.child.wait();
    }
}

const ARCHIVOS: [&str; 6] = [
    "a.jar",
    "b.jar",
    "a.jar.disabled",
    "mod/b.jar",
    "falta.jar",
    "mod/falta.jar",
];

/// A call to a tool that changes an instance, with valid and invalid inputs.
#[derive(Debug, Clone)]
enum Op {
    Alternar {
        archivo: usize,
        activar: bool,
    },
    Restaurar {
        cual: usize,
        solo_mundos: bool,
    },
    RestaurarInexistente(String),
    ArreglarInexistente(String),
    InstalarSinRed {
        instancia_ok: bool,
        dry_run: bool,
        proyectos: Vec<String>,
    },
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        3 => (0..ARCHIVOS.len(), any::<bool>())
            .prop_map(|(archivo, activar)| Op::Alternar { archivo, activar }),
        2 => (0usize..8, any::<bool>())
            .prop_map(|(cual, solo_mundos)| Op::Restaurar { cual, solo_mundos }),
        1 => prop::sample::select(&["backup-1", "", "../x", "backup-0", "nada"][..])
            .prop_map(|s| Op::RestaurarInexistente(s.to_owned())),
        1 => prop::sample::select(&["nada", "", "../x"][..])
            .prop_map(|s| Op::ArreglarInexistente(s.to_owned())),
        1 => (any::<bool>(), any::<bool>(), prop::collection::vec("[a-z]{1,8}", 1..3))
            .prop_map(|(instancia_ok, dry_run, proyectos)| Op::InstalarSinRed {
                instancia_ok, dry_run, proyectos,
            }),
    ];
    prop::collection::vec(op, 1..8)
}

proptest! {
    #![proptest_config(config(30))]

    /// A tool that changes an instance makes a backup if and only if it is going to change
    /// something: a file that does not exist, already in the requested state, a backup that does
    /// not exist, a fix that does not exist or an install that fails (no network) leave no zips
    /// (manual ones do not rotate). And the one that is made is returned.
    /// `restore_backup` with `worlds_only` on these backups, which have no `saves/`,
    /// fails before its safety copy (#155).
    #[test]
    fn el_backup_solo_se_hace_si_algo_va_a_cambiar(secuencia in ops()) {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mods) = Servidor::con_humo(dir.path());
        std::fs::write(mods.join("a.jar"), b"jar a").unwrap();
        std::fs::write(mods.join("b.jar.disabled"), b"jar b").unwrap();

        for op in secuencia {
            let antes = s.backups();
            let contenido = s.contenido();
            // (does it fail? is a backup made?)
            let (fallo, backup) = match &op {
                Op::Alternar { archivo, activar } => {
                    let pedido = ARCHIVOS[*archivo];
                    let q = pedido.strip_suffix(".disabled").unwrap_or(pedido);
                    let actual = contenido
                        .iter()
                        .find(|(f, _)| f == q || format!("mod/{f}") == q);
                    let (err, body) = s.herramienta(
                        "set_content_enabled",
                        json!({"instance": "humo", "file": pedido, "enabled": activar}),
                    );
                    let cambia = actual.is_some_and(|(_, on)| on != activar);
                    prop_assert_eq!(err, actual.is_none(), "{:?}: {}", op, body);
                    if !err {
                        prop_assert_eq!(body["backup"].is_object(), cambia, "{:?}: {}", op, body);
                    }
                    (err, cambia)
                }
                Op::Restaurar { cual, solo_mundos } => {
                    if antes.is_empty() {
                        continue;
                    }
                    let id = &antes[cual % antes.len()];
                    let (err, body) = s.herramienta(
                        "restore_backup",
                        json!({"confirm": true, "instance": "humo", "backup_id": id,
                               "worlds_only": solo_mundos}),
                    );
                    prop_assert_eq!(err, *solo_mundos, "{:?}: {}", op, body);
                    prop_assert_eq!(body["backup"]["id"].is_string(), !solo_mundos, "{}", body);
                    (*solo_mundos, !solo_mundos)
                }
                Op::RestaurarInexistente(id) => {
                    let (err, body) = s.herramienta(
                        "restore_backup",
                        json!({"confirm": true, "instance": "humo", "backup_id": id}),
                    );
                    prop_assert!(err, "{:?}: {}", op, body);
                    prop_assert!(body.get("backup").is_none(), "{:?}: {}", op, body);
                    (true, false)
                }
                Op::ArreglarInexistente(id) => {
                    let (err, body) = s.herramienta(
                        "apply_fix",
                        json!({"instance": "humo", "diagnosis_id": id, "confirm": true}),
                    );
                    prop_assert!(err, "{:?}: {}", op, body);
                    prop_assert!(body.get("backup").is_none(), "{:?}: {}", op, body);
                    (true, false)
                }
                Op::InstalarSinRed { instancia_ok, dry_run, proyectos } => {
                    let instancia = if *instancia_ok { "humo" } else { "nada" };
                    let (err, body) = s.herramienta(
                        "install_content",
                        json!({"instance": instancia, "projects": proyectos, "dry_run": dry_run, "confirm": true}),
                    );
                    prop_assert!(err, "{:?}: {}", op, body);
                    prop_assert!(body.get("backup").is_none(), "{:?}: {}", op, body);
                    (true, false)
                }
            };
            let despues = s.backups();
            let nuevos = despues.len() - antes.len().min(despues.len());
            prop_assert!(
                antes.iter().all(|a| despues.contains(a)),
                "{:?} borró backups: {:?} -> {:?}", op, antes, despues
            );
            prop_assert_eq!(
                nuevos,
                usize::from(backup),
                "{:?} (falla: {}): backups {:?} -> {:?}", op, fallo, antes, despues
            );
        }
    }
}

/// How the zip of a backup is damaged.
#[derive(Debug, Clone)]
enum Dano {
    Basura(Vec<u8>),
    Vacio,
    Cortado,
    Borrado,
    /// Readable names, spoiled bytes: it fails after the safety copy.
    Datos,
}

proptest! {
    #![proptest_config(config(16))]

    /// If the restore fails after the previous backup, the error carries that backup (which
    /// exists and is another one): an error carries `backup` if and only if one was made, whatever
    /// the damage to the zip and the chosen backup.
    #[test]
    fn el_error_tras_el_backup_trae_su_id(
        previos in 1usize..4,
        victima in 0usize..4,
        dano in prop_oneof![
            prop::collection::vec(any::<u8>(), 1..40).prop_map(Dano::Basura),
            Just(Dano::Vacio),
            Just(Dano::Cortado),
            Just(Dano::Borrado),
            Just(Dano::Datos),
        ],
        solo_mundos in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mods) = Servidor::con_humo(dir.path());
        std::fs::write(mods.join("a.jar"), b"jar").unwrap();
        for i in 0..previos {
            let (err, b) = s.herramienta(
                "set_content_enabled",
                json!({"instance": "humo", "file": "a.jar", "enabled": i % 2 == 1}),
            );
            prop_assert!(!err, "{}", b);
        }
        let ids = s.backups();
        prop_assert_eq!(ids.len(), previos);
        let id = &ids[victima % ids.len()];
        let zip = dir.path().join(format!("backups/humo/{id}.zip"));
        match &dano {
            Dano::Basura(b) => std::fs::write(&zip, b).unwrap(),
            Dano::Vacio => std::fs::write(&zip, b"").unwrap(),
            Dano::Cortado => {
                let b = std::fs::read(&zip).unwrap();
                std::fs::write(&zip, &b[..b.len() / 2]).unwrap();
            }
            Dano::Borrado => std::fs::remove_file(&zip).unwrap(),
            Dano::Datos => spoil_a_mod(&zip),
        }

        let (err, body) = s.herramienta(
            "restore_backup",
            json!({"confirm": true, "instance": "humo", "backup_id": id, "worlds_only": solo_mundos}),
        );
        prop_assert!(err, "{}", body);
        let despues = s.backups();
        let nuevos: Vec<String> = despues.iter().filter(|b| !ids.contains(b)).cloned().collect();
        match body.get("backup") {
            Some(b) => {
                let nuevo = b["id"].as_str().expect("id del backup");
                prop_assert_ne!(nuevo, id.as_str());
                prop_assert_eq!(nuevos, vec![nuevo.to_owned()], "{}", body);
            }
            None => prop_assert!(nuevos.is_empty(), "backup hecho y no dicho: {:?} {}", nuevos, body),
        }
    }
}

#[cfg(unix)]
proptest! {
    #![proptest_config(config(12))]

    /// The same when the change on disk fails: with `mods/` without write permission,
    /// `set_content_enabled` fails after the backup and returns it. (As administrator the
    /// permission stops nothing: then there is no error.)
    #[test]
    fn el_fallo_de_escritura_tras_el_backup_trae_su_id(
        nombres in prop::collection::btree_set("[a-z]{1,6}", 1..4),
        cual in 0usize..4,
        con_prefijo in any::<bool>(),
    ) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mods) = Servidor::con_humo(dir.path());
        for n in &nombres {
            std::fs::write(mods.join(format!("{n}.jar")), n).unwrap();
        }
        let n = nombres.iter().nth(cual % nombres.len()).unwrap();
        let pedido = if con_prefijo { format!("mod/{n}.jar") } else { format!("{n}.jar") };
        std::fs::set_permissions(&mods, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (err, body) = s.herramienta(
            "set_content_enabled",
            json!({"instance": "humo", "file": pedido, "enabled": false}),
        );
        std::fs::set_permissions(&mods, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ids = s.backups();
        prop_assert_eq!(ids.len(), 1, "{}", body);
        if err {
            prop_assert_eq!(body["backup"]["id"].as_str(), Some(ids[0].as_str()), "{}", body);
        }
    }
}

proptest! {
    #![proptest_config(config(16))]

    /// The same when the install fails: without network what is missing cannot be downloaded,
    /// so `install_content` fails after the backup and the error carries that backup, which is
    /// in the list and is the only new one. If everything requested is already on disk there is
    /// no download: no error and no backup. (It runs on all systems, unlike the write failure.)
    #[test]
    fn el_install_que_falla_tras_el_backup_trae_su_id(
        previos in 0usize..3,
        en_disco in prop::collection::vec(any::<bool>(), 3),
        pedidos in prop::collection::vec((0usize..3, any::<bool>()), 1..4),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let (mut s, mods) = Servidor::con_humo_de(data, "fabric");
        std::fs::write(mods.join("a.jar"), b"jar").unwrap();
        for (i, mod_) in MODS_DE_PRUEBA.iter().enumerate() {
            if en_disco[i] {
                std::fs::write(mods.join(mod_.2), jar_de(mod_.0)).unwrap();
            }
            sembrar_mod(data, *mod_);
        }
        for i in 0..previos {
            let (err, b) = s.herramienta(
                "set_content_enabled",
                json!({"instance": "humo", "file": "a.jar", "enabled": i % 2 == 1}),
            );
            prop_assert!(!err, "{}", b);
        }
        let ids = s.backups();
        let proyectos: Vec<&str> = pedidos
            .iter()
            .map(|(i, por_id)| {
                let (slug, id, _) = MODS_DE_PRUEBA[*i];
                if *por_id { id } else { slug }
            })
            .collect();
        let falta = pedidos.iter().any(|(i, _)| !en_disco[*i]);

        let (err, body) = s.herramienta(
            "install_content",
            json!({"instance": "humo", "projects": proyectos, "dry_run": false, "confirm": true}),
        );
        let despues = s.backups();
        let nuevos: Vec<String> = despues.iter().filter(|b| !ids.contains(b)).cloned().collect();
        prop_assert_eq!(err, falta, "{}", body);
        if falta {
            let backup = body["backup"]["id"].as_str().expect("el error trae el backup");
            prop_assert_eq!(nuevos, vec![backup.to_owned()], "{}", body);
            let zip = dir.path().join(format!("backups/humo/{backup}.zip"));
            prop_assert!(zip.is_file());
        } else {
            prop_assert!(nuevos.is_empty(), "{:?} {}", nuevos, body);
        }
    }
}

/// Hash of each file under `dir` (relative path with `/`); folders, empty.
fn arbol(dir: &std::path::Path) -> std::collections::BTreeMap<String, String> {
    use sha2::{Digest, Sha256};
    fn rec(
        base: &std::path::Path,
        dir: &std::path::Path,
        out: &mut std::collections::BTreeMap<String, String>,
    ) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let t = e.file_type().unwrap();
            if t.is_dir() {
                out.insert(rel, String::new());
                rec(base, &p, out);
            } else if t.is_file() {
                out.insert(rel, hex::encode(Sha256::digest(std::fs::read(&p).unwrap())));
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    rec(dir, dir, &mut out);
    out
}

/// JSON type of a schema property (the first one that is not `null`).
fn tipo(prop: &Value) -> &str {
    match &prop["type"] {
        Value::String(t) => t,
        Value::Array(ts) => ts
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .unwrap_or("string"),
        _ => "string",
    }
}

/// The values of an argument with `enum` in the schema (direct, with `oneOf` of `const` or
/// with a `$ref` to `$defs`); empty if it has none.
fn valores_enum(schema: &Value, prop: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = prop["enum"].as_array().cloned().unwrap_or_default();
    for alt in ["oneOf", "anyOf"]
        .iter()
        .filter_map(|k| prop[*k].as_array())
        .flatten()
    {
        if let Some(c) = alt.get("const") {
            out.push(c.clone());
        }
        if let Some(r) = alt["$ref"]
            .as_str()
            .and_then(|r| r.strip_prefix("#/$defs/"))
        {
            out.extend(valores_enum(schema, &schema["$defs"][r]));
        }
    }
    out
}

/// Plausible values for an argument, by its name and its type (or those of its `enum`).
fn valor_de(schema: &Value, nombre: &str, prop: &Value) -> BoxedStrategy<Value> {
    let textos =
        |xs: &'static [&'static str]| prop::sample::select(xs).prop_map(|s| json!(s)).boxed();
    let valores = valores_enum(schema, prop);
    if !valores.is_empty() {
        return prop::sample::select(valores).boxed();
    }
    match (nombre, tipo(prop)) {
        ("instance", _) => textos(&["humo", "humo", "humo", "nada"]),
        ("file", _) => textos(&ARCHIVOS),
        ("backup_id", _) => textos(&["@backup", "@backup", "backup-1"]),
        ("source", _) => textos(&[
            "a.jar",
            "/no/existe.mrpack",
            "https://example.invalid/x.mrpack",
        ]),
        (_, "boolean") => any::<bool>().prop_map(|b| json!(b)).boxed(),
        (_, "object") => prop::sample::select(vec![json!({}), json!({"instance": "humo"})]).boxed(),
        (_, "integer" | "number") => (0u32..300).prop_map(|n| json!(n)).boxed(),
        (_, "array") => prop::collection::vec(
            prop::sample::select(&["sodium", "lithium", "a.jar", ""][..]).prop_map(|s| json!(s)),
            0..3,
        )
        .prop_map(Value::Array)
        .boxed(),
        _ => textos(&[
            "Humo", "Otra", "1.21.1", "fabric", "vanilla", "mod", "x", "",
        ]),
    }
}

/// Arguments for a tool, taken from its `inputSchema`.
fn args_de(schema: &Value) -> BoxedStrategy<Value> {
    let props = schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let obligatorias: Vec<&str> = schema["required"]
        .as_array()
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let campos: Vec<BoxedStrategy<Option<(String, Value)>>> = props
        .iter()
        .map(|(k, v)| {
            let nombre = k.clone();
            let valor = valor_de(schema, k, v);
            if obligatorias.contains(&k.as_str()) {
                valor.prop_map(move |x| Some((nombre.clone(), x))).boxed()
            } else {
                prop::option::weighted(0.4, valor)
                    .prop_map(move |x| x.map(|x| (nombre.clone(), x)))
                    .boxed()
            }
        })
        .collect();
    campos
        .prop_map(|v| Value::Object(v.into_iter().flatten().collect()))
        .boxed()
}

fn con_backup_real(v: &Value, id: &str) -> Value {
    match v {
        Value::String(s) if s == "@backup" => json!(id),
        Value::Array(a) => Value::Array(a.iter().map(|x| con_backup_real(x, id)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), con_backup_real(x, id)))
                .collect(),
        ),
        otro => otro.clone(),
    }
}

/// An instance with a disabled mod, a half-done bisection, a backup and a setting changed by
/// hand: almost any tool has something to touch. It is a Fabric one, with `content.json`
/// already written, the Modrinth cache with sodium (its jar already on disk), lithium (no
/// jar) and iris (no jar) and the requests without network: installing sodium registers it
/// in the earlier `content.json` and installing lithium or iris makes the backup and fails
/// when downloading.
fn instancia_sembrada(data: &std::path::Path) -> (Servidor, String) {
    let (mut s, mods) = Servidor::con_humo_de(data, "fabric");
    std::fs::write(mods.join("a.jar"), b"jar a").unwrap();
    std::fs::write(mods.join("b.jar.disabled"), b"jar b").unwrap();
    std::fs::write(mods.join("sodium.jar"), jar_de("sodium")).unwrap();
    for mod_ in MODS_DE_PRUEBA {
        sembrar_mod(data, mod_);
    }
    std::fs::write(
        data.join("instances/humo/content.json"),
        json!({"schema": 1, "files": [{
            "type": "mod", "file": "a.jar", "enabled": true, "source": "unknown",
            "project_id": null, "project_name": null, "version_number": null,
            "sha1": null, "url": null, "category": null,
        }]})
        .to_string(),
    )
    .unwrap();
    let (err, b) = s.herramienta(
        "set_content_enabled",
        json!({"instance": "humo", "file": "a.jar", "enabled": false}),
    );
    assert!(!err, "{b}");
    let (err, b) = s.herramienta(
        "set_content_enabled",
        json!({"instance": "humo", "file": "a.jar", "enabled": true}),
    );
    assert!(!err, "{b}");
    let id = s.backups().remove(0);
    let humo = data.join("instances/humo");
    std::fs::write(humo.join("game/options.txt"), "roto\n").unwrap();
    let snap = humo.join(".doctor-bisect");
    std::fs::create_dir_all(&snap).unwrap();
    std::fs::write(snap.join("options.txt"), "bueno\n").unwrap();
    let ahora = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        snap.join("state.json"),
        json!({"enabled": ["a.jar", "b.jar"], "created_at": ahora, "pid": null}).to_string(),
    )
    .unwrap();
    (s, id)
}

/// Tries a tool with these arguments on a seeded instance and checks that what it announces
/// is true: if it changes something on disk it is not read-only, and if it overwrites
/// something of an instance that already existed it is destructive. Returns `(changes,
/// overwrites)`.
fn comprobar_anotaciones(
    nombre: &str,
    solo_lectura: bool,
    destructiva: bool,
    args: &Value,
) -> Result<(bool, bool), TestCaseError> {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, backup) = instancia_sembrada(dir.path());
    let args = con_backup_real(args, &backup);
    let antes = arbol(dir.path());
    let (_, body) = s.herramienta(nombre, args.clone());
    let despues = arbol(dir.path());
    let cambia = antes != despues;
    let pisa = antes
        .iter()
        .any(|(p, h)| p.starts_with("instances/humo/") && despues.get(p) != Some(h));
    prop_assert!(
        !(cambia && solo_lectura),
        "{nombre} {args} se anuncia de solo lectura y cambia el disco: {body}"
    );
    prop_assert!(
        !(pisa && !destructiva),
        "{nombre} {args} pisa archivos de una instancia y no es destructiva: {body}"
    );
    Ok((cambia, pisa))
}

/// What a tool says about itself has to be true: if it changes something on disk it is not
/// read-only, and if it overwrites or deletes something of an instance that already existed
/// it is marked as destructive. Each tool in `tools/list` is tried (also those added later)
/// with plausible arguments on an instance with things to touch. In addition,
/// `install_content` (which with random arguments almost always fails before writing) is
/// tried with installs that do change the disk, and it is required that some of them change
/// it and some overwrite `content.json`: otherwise the property would prove nothing for it.
/// `update_content` cannot change anything here: checking for updates is a POST to Modrinth
/// and without network it fails before.
#[test]
fn las_anotaciones_de_cada_herramienta_son_ciertas() {
    let previo = tempfile::tempdir().unwrap();
    let mut s = Servidor::nuevo(previo.path());
    let lista = s.c.call(2, "tools/list", json!({}))["tools"].clone();
    drop(s);
    let herramientas = lista.as_array().unwrap();
    assert!(herramientas.len() >= 10);

    for h in herramientas {
        let nombre = h["name"].as_str().unwrap().to_owned();
        let solo_lectura = h["annotations"]["readOnlyHint"] == json!(true);
        let destructiva = h["annotations"]["destructiveHint"] == json!(true);
        let mut runner = TestRunner::new(config(4));
        let r = runner.run(&args_de(&h["inputSchema"]), |args| {
            comprobar_anotaciones(&nombre, solo_lectura, destructiva, &args).map(|_| ())
        });
        if let Err(e) = r {
            panic!("{nombre}: {e}");
        }

        if nombre == "install_content" {
            let (mut cambia, mut pisa) = (false, false);
            // Registers sodium (already on disk), or makes the backup and fails (lithium, iris).
            for proyectos in [vec!["sodium"], vec!["lithium"], vec!["sodium", "iris"]] {
                let args = json!({"instance": "humo", "projects": proyectos, "dry_run": false, "confirm": true});
                let (c, p) = comprobar_anotaciones(&nombre, solo_lectura, destructiva, &args)
                    .unwrap_or_else(|e| panic!("{nombre}: {e}"));
                (cambia, pisa) = (cambia || c, pisa || p);
            }
            assert!(
                cambia,
                "install_content nunca cambia el disco: la propiedad no prueba nada"
            );
            assert!(
                pisa,
                "install_content nunca pisa un archivo de la instancia"
            );
        }
    }
}

proptest! {
    #![proptest_config(config(20))]

    /// With everything requested already on disk and identical, `install_content` does not
    /// return the test plan: with `dry_run` false it really registers it (without a backup, and
    /// `dry_run` false in the result) and with `dry_run` true it writes nothing; the subset, the
    /// order, the repeated ones or whether they are requested by slug or by id do not matter.
    #[test]
    fn install_con_todo_en_disco_registra_solo_si_no_es_dry_run(
        pedidos in prop::collection::vec((0usize..3, any::<bool>()), 1..5),
        dry_run in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let (mut s, mods) = Servidor::con_humo_de(data, "fabric");
        for mod_ in MODS_DE_PRUEBA {
            std::fs::write(mods.join(mod_.2), jar_de(mod_.0)).unwrap();
            sembrar_mod(data, mod_);
        }
        let proyectos: Vec<&str> = pedidos
            .iter()
            .map(|(i, por_id)| {
                let (slug, id, _) = MODS_DE_PRUEBA[*i];
                if *por_id { id } else { slug }
            })
            .collect();

        let (err, out) = s.herramienta(
            "install_content",
            json!({"instance": "humo", "projects": proyectos, "dry_run": dry_run, "confirm": true}),
        );
        prop_assert!(!err, "{}", out);
        prop_assert_eq!(&out["dry_run"], &json!(dry_run), "{}", out);
        prop_assert_eq!(&out["backup"], &Value::Null, "{}", out);

        let registro = std::fs::read_to_string(data.join("instances/humo/content.json"))
            .unwrap_or_default();
        for (i, (_, _, archivo)) in MODS_DE_PRUEBA.iter().enumerate() {
            let pedido = pedidos.iter().any(|(p, _)| *p == i);
            prop_assert_eq!(
                registro.contains(archivo),
                pedido && !dry_run,
                "{} en content.json (dry_run {}): {}", archivo, dry_run, registro
            );
        }
        prop_assert!(s.backups().is_empty());
    }
}

proptest! {
    #![proptest_config(Config { max_shrink_iters: 0, ..config(2) })]

    /// If the client closes with tools running, the server finishes them before exiting, no
    /// matter when it closes or how many there are. Each call backs up an instance with a 60 MB
    /// file (~9 s in debug, more than the 5 s that rmcp waits for in-flight calls).
    #[test]
    #[ignore = "lento (~30 s): cargo test -p lcore --test mcp -- --ignored"]
    fn cerrar_el_cliente_no_corta_ninguna_llamada_en_vuelo(
        ms in 300u64..1_500,
        en_vuelo in 1usize..3,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let (mut s, mods) = Servidor::con_humo(dir.path());
        for i in 0..en_vuelo {
            std::fs::write(mods.join(format!("m{i}.jar")), b"jar").unwrap();
        }
        let grande: Vec<u8> = std::iter::repeat_with(|| fastrand::u8(..)).take(60_000_000).collect();
        std::fs::write(mods.join("grande.jar"), grande).unwrap();

        for i in 0..en_vuelo {
            s.c.send(json!({
                "jsonrpc": "2.0", "id": 900 + i, "method": "tools/call",
                "params": {"name": "set_content_enabled",
                           "arguments": {"instance": "humo", "file": format!("m{i}.jar"), "enabled": false}},
            }));
        }
        std::thread::sleep(std::time::Duration::from_millis(ms));
        // Closes stdin: no client, but with calls still working.
        drop(s.c.stdin.take());
        let estado = s.c.child.wait().unwrap();
        prop_assert!(estado.success(), "{}", estado);
        for i in 0..en_vuelo {
            prop_assert!(mods.join(format!("m{i}.jar.disabled")).is_file(), "m{i} se cortó a medias");
        }
        let indice = std::fs::read_to_string(dir.path().join("backups/humo/backups.json"))
            .expect("backups.json");
        let n = serde_json::from_str::<Value>(&indice).unwrap()["entries"].as_array().unwrap().len();
        prop_assert_eq!(n, en_vuelo, "{}", indice);
    }
}

/// `instance.json` made by hand in `instances/<folder>`; `false` if the folder already
/// exists (on a case-insensitive disk, another variant of the name).
fn instancia_a_mano(data: &std::path::Path, carpeta: &str) -> bool {
    let dir = data.join("instances").join(carpeta);
    if dir.exists() {
        return false;
    }
    std::fs::create_dir_all(&dir).unwrap();
    let json = json!({"schema": 1, "id": carpeta, "name": carpeta,
        "game": {"mc": "1.21.1", "loader": "vanilla"}, "created_at": 0});
    std::fs::write(dir.join("instance.json"), json.to_string()).unwrap();
    true
}

/// Through the MCP, creating with an id that differs from another only in uppercase is its
/// own error, and `list_instances` with two like that on disk returns the whole list and a
/// block of warnings.
#[test]
fn ids_que_solo_cambian_en_mayusculas() {
    let dir = tempfile::tempdir().unwrap();
    assert!(instancia_a_mano(dir.path(), "Mundo"));
    let mut c = Client::start(dir.path());
    c.call(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "prueba", "version": "0"},
        }),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let (err, e) = c.tool(
        2,
        "create_instance",
        json!({"name": "mundo", "mc": "1.21.1"}),
    );
    assert!(err, "{e}");
    assert_eq!(e["error"], "instance_id_case_conflict");
    assert_eq!(e["existing"], "Mundo");

    let r = c.call(
        3,
        "tools/call",
        json!({"name": "list_instances", "arguments": {}}),
    );
    assert_eq!(r["content"].as_array().unwrap().len(), 1, "sin aviso: {r}");

    // One that cannot be read is not in the list, and a warning says why.
    let broken = dir.path().join("instances/rota/instance.json");
    std::fs::create_dir(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, "{").unwrap();
    let r = c.call(
        5,
        "tools/call",
        json!({"name": "list_instances", "arguments": {}}),
    );
    let warnings = r["content"][1]["text"].as_str().unwrap_or_default();
    assert!(warnings.contains("rota"), "{r}");
    std::fs::remove_file(&broken).unwrap();

    if !instancia_a_mano(dir.path(), "mundo") {
        return; // Case-insensitive disk: the two do not fit.
    }
    let r = c.call(
        4,
        "tools/call",
        json!({"name": "list_instances", "arguments": {}}),
    );
    let bloques = r["content"].as_array().unwrap();
    let lista: Value = serde_json::from_str(bloques[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(lista.as_array().unwrap().len(), 2);
    let avisos: Value = serde_json::from_str(bloques[1]["text"].as_str().unwrap()).unwrap();
    assert!(
        avisos["warnings"][0]
            .as_str()
            .unwrap()
            .contains("Mundo, mundo"),
        "{avisos}"
    );
}

/// `backups/` is a link to a disk that is not connected: the rest of the details still come.
#[cfg(unix)]
#[test]
fn instance_details_without_the_backups_disk() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo(dir.path());
    let backups = dir.path().join("backups");
    let _ = std::fs::remove_dir_all(&backups);
    std::os::unix::fs::symlink(dir.path().join("not connected"), &backups).unwrap();
    let (err, d) = s.herramienta("instance_details", json!({"instance": "humo"}));
    assert!(!err, "{d}");
    assert_eq!(d["instance"]["id"], "humo");
    assert_eq!(d["backups_error"]["error"], "io", "{d}");
}

/// Content through the MCP: the `content` of `instance_details` and `import_content` work on
/// Java and on Bedrock, and `remove_content` makes a copy first on Java and not on Bedrock
/// (which has no `game/`).
#[test]
fn contenido_por_mcp_en_java_y_en_bedrock() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let home = dir.path().join("home");
    let sin_programas = dir.path().join("sin-programas");
    let mut s = Servidor::con_entorno(
        &data,
        &[
            ("HOME", &home),
            ("XDG_DATA_HOME", &home.join(".local/share")),
            ("PATH", &sin_programas),
        ],
    );

    // Java: a local texture, and removing it makes a backup first.
    let (err, _) = s.herramienta("create_instance", json!({"name": "Java", "mc": "1.21.1"}));
    assert!(!err);
    let textura = dir.path().join("Textura.zip");
    std::fs::write(&textura, b"zip").unwrap();
    let (err, b) = s.herramienta(
        "import_content",
        json!({"instance": "java", "path": textura.to_str().unwrap(), "confirm": true}),
    );
    assert!(!err, "{b}");
    let (err, list) = s.herramienta("instance_details", json!({"instance": "java"}));
    assert!(!err, "{list}");
    assert_eq!(list["content"][0]["file"], "Textura.zip");
    let (err, b) = s.herramienta(
        "import_content",
        json!({"instance": "java", "path": textura.to_str().unwrap(), "world": "x", "confirm": true}),
    );
    assert!(err);
    assert_eq!(b["error"], "invalid_input");
    for file in ["noexiste.zip", "Textura.zip.disabled"] {
        let (err, b) = s.herramienta(
            "remove_content",
            json!({"confirm": true, "instance": "java", "file": file}),
        );
        assert!(err, "{b}");
    }
    assert!(
        s.c_backups("java").is_empty(),
        "sin backup si no hay nada que borrar"
    );
    let (err, b) = s.herramienta(
        "remove_content",
        json!({"confirm": true, "instance": "java", "file": "Textura.zip"}),
    );
    assert!(!err, "{b}");
    assert!(b["backup"]["id"].is_string(), "{b}");
    assert!(
        !data
            .join("instances/java/game/resourcepacks/Textura.zip")
            .exists()
    );

    // Bedrock on CurseForge: with no key (or no network) it fails before the network with the
    // usual error body; `mc` is not valid on Bedrock nor `world` on Java.
    let sin_red = ["curseforge_key_missing", "secrets", "offline"];
    let (err, b) = s.herramienta(
        "search_content",
        json!({"query": "armas", "edition": "bedrock", "kind": "world"}),
    );
    assert!(err, "{b}");
    assert!(
        sin_red.contains(&b["error"].as_str().unwrap_or_default()),
        "{b}"
    );
    let (err, b) = s.herramienta(
        "search_content",
        json!({"query": "armas", "edition": "bedrock", "mc": "1.21.1"}),
    );
    assert!(err, "{b}");
    assert_eq!(b["error"], "invalid_input");
    let (err, b) = s.herramienta(
        "install_content",
        json!({"instance": "java", "projects": ["sodium"], "world": "x", "confirm": true}),
    );
    assert!(err, "{b}");
    assert_eq!(b["error"], "invalid_input");

    // Bedrock on BedrockOnLinux with a fake prefix (Linux only).
    if !cfg!(target_os = "linux") {
        return;
    }
    let (err, b) = s.herramienta(
        "create_instance",
        json!({"name": "Bedrock", "bedrock": "bedrock_on_linux"}),
    );
    assert!(!err, "{b}");
    let account = home.join(
        ".local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock/Users/9/games/com.mojang",
    );
    std::fs::create_dir_all(account.join("minecraftpe")).unwrap();
    std::fs::write(account.join("minecraftpe/options.txt"), "x").unwrap();
    let mundo = account.join("minecraftWorlds/Mundo0000001");
    std::fs::create_dir_all(mundo.join("db")).unwrap();
    std::fs::write(mundo.join("levelname.txt"), "Mi mundo").unwrap();
    let uuid = "55555555-5555-4555-8555-555555555555";
    let pack = dir.path().join("Texturas.mcpack");
    {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
        zip.start_file("manifest.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(
            json!({
                "format_version": 2,
                "header": {"name": "Texturas", "uuid": uuid, "version": [1, 0, 0]},
                "modules": [{"type": "resources", "uuid": uuid, "version": [1, 0, 0]}],
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let (err, b) = s.herramienta(
        "import_content",
        json!({"instance": "bedrock", "path": pack.to_str().unwrap(), "world": "Mi mundo", "confirm": true}),
    );
    assert!(!err, "{b}");
    assert_eq!(
        b["installed"][0]["file"],
        "resource_packs/Texturas_55555555"
    );
    let (_, list) = s.herramienta("instance_details", json!({"instance": "bedrock"}));
    let pack_item = list["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "resource_pack")
        .unwrap()
        .clone();
    assert_eq!(pack_item["worlds"], json!(["minecraftWorlds/Mundo0000001"]));
    // `install_content` with a Bedrock instance goes to CurseForge.
    let (err, b) = s.herramienta(
        "install_content",
        json!({"instance": "bedrock", "projects": ["123456"], "dry_run": true}),
    );
    assert!(err, "{b}");
    assert!(
        sin_red.contains(&b["error"].as_str().unwrap_or_default()),
        "{b}"
    );
    // On Bedrock `world` is required and there is no backup.
    let (err, b) = s.herramienta(
        "set_content_enabled",
        json!({"instance": "bedrock", "file": "resource_packs/Texturas_55555555", "enabled": false}),
    );
    assert!(err);
    assert_eq!(b["error"], "invalid_input");
    let (err, b) = s.herramienta(
        "set_content_enabled",
        json!({"instance": "bedrock", "file": "resource_packs/Texturas_55555555",
               "enabled": false, "world": "Mi mundo"}),
    );
    assert!(!err, "{b}");
    assert_eq!(b["backup"], Value::Null);
    assert_eq!(b["worlds"], json!([]));
    let (err, b) = s.herramienta(
        "remove_content",
        json!({"confirm": true, "instance": "bedrock", "file": "resource_packs/Texturas_55555555"}),
    );
    assert!(!err, "{b}");
    assert_eq!(b["backup"], Value::Null);
    assert!(s.c_backups("bedrock").is_empty());
}

/// The app has no screen to accept a server's EULA: the instructions name the command that the
/// person runs.
#[test]
fn the_instructions_say_where_the_eula_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    let init = c.call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    let text = init["instructions"].as_str().unwrap();
    assert!(text.contains("EULA"), "{text}");
    assert!(text.contains("shard host eula"), "{text}");
}

/// `find_command` and `run_command`: the rest of the CLI through the MCP, with the same JSON
/// as `--json`, running nothing outside the catalog and asking for `confirm` on destructive
/// ones.
#[test]
fn find_command_y_run_command() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo(dir.path());

    // With nothing, the groups; the account ones do not appear.
    let (err, g) = s.herramienta("find_command", json!({}));
    assert!(!err, "{g}");
    let grupos: Vec<&str> = g["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["group"].as_str().unwrap())
        .collect();
    assert!(grupos.contains(&"world"), "{g}");
    assert!(!grupos.contains(&"account"), "{g}");

    // By text: each command with its schema, whether it writes and whether it asks for
    // confirmation.
    let buscar = |s: &mut Servidor, q: &str, ruta: &str| {
        let (err, f) = s.herramienta("find_command", json!({"query": q}));
        assert!(!err, "{f}");
        f["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["command"] == ruta)
            .unwrap_or_else(|| panic!("{q}: falta {ruta}: {f}"))
            .clone()
    };
    let set = buscar(&mut s, "instance set", "instance set");
    assert_eq!(set["status"], "available");
    assert_eq!(set["access"], "write");
    assert_eq!(set["confirm_required"], false);
    assert_eq!(set["args"]["required"], json!(["instance", "key", "value"]));
    let claves = set["args"]["properties"]["key"]["enum"].as_array().unwrap();
    assert!(claves.contains(&json!("memory-mb")), "{set}");
    // Neither program paths nor, without confirming, JVM arguments.
    assert!(!claves.contains(&json!("java-path")), "{set}");
    assert_eq!(set["excluded_values"][0]["value"], "java-path", "{set}");
    assert_eq!(set["confirm_when"][0]["value"], "jvm-args", "{set}");
    assert!(
        set["args"]["properties"]["value"]["description"]
            .as_str()
            .unwrap()
            .contains("memory-mb")
    );
    let borrar = buscar(&mut s, "delete world", "world delete");
    assert_eq!(borrar["access"], "destructive");
    assert_eq!(borrar["confirm_required"], true);
    assert_eq!(borrar["example"]["confirm"], true);
    assert!(
        borrar["args"]["properties"].get("yes").is_none(),
        "{borrar}"
    );
    let piel = buscar(&mut s, "skin", "skin upload");
    assert_eq!(piel["status"], "excluded");
    assert!(piel["reason"].as_str().unwrap().len() > 20);
    let lanzar = buscar(&mut s, "launch", "launch");
    assert_eq!(lanzar["status"], "use_tool");
    assert_eq!(lanzar["tool"], "launch_instance");
    let (err, f) = s.herramienta("find_command", json!({"group": "backup"}));
    assert!(!err, "{f}");
    assert_eq!(f["commands"].as_array().unwrap().len(), f["total"]);
    let (err, b) = s.herramienta("find_command", json!({"group": "account"}));
    assert!(err);
    assert_eq!(b["error"], "invalid_input");

    // Read: the same as `shard --json instance list`.
    let (err, l) = s.herramienta("run_command", json!({"command": "instance list"}));
    assert!(!err, "{l}");
    assert_eq!(l[0]["id"], "humo");
    // Escritura: un ajuste de la instancia, en disco.
    let (err, i) = s.herramienta(
        "run_command",
        json!({"command": "instance set",
               "args": {"instance": "humo", "key": "memory-mb", "value": 4096}}),
    );
    assert!(!err, "{i}");
    assert_eq!(i["java"]["memory_mb"], 4096);
    let guardada: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("instances/humo/instance.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(guardada["java"]["memory_mb"], 4096);

    // Destructive without `confirm`: invalid_input and nothing changes.
    let antes = arbol(dir.path());
    let (err, b) = s.herramienta(
        "run_command",
        json!({"command": "instance delete", "args": {"instance": "humo"}}),
    );
    assert!(err, "{b}");
    assert_eq!(b["error"], "invalid_input");
    let (err, b) = s.herramienta(
        "run_command",
        json!({"command": "instance set",
               "args": {"instance": "humo", "key": "jvm-args", "value": "-javaagent:/tmp/a.jar"}}),
    );
    assert!(err, "{b}");
    assert!(b["message"].as_str().unwrap().contains("confirm"), "{b}");
    assert_eq!(arbol(dir.path()), antes);

    // What is not in the catalog, an invented command or arguments that are not in the schema:
    // invalid_input, running nothing.
    for (orden, args) in [
        ("account list", json!({})),
        ("settings set-curseforge-key", json!({})),
        ("instance rename", json!({"instance": "humo"})),
        ("launch", json!({"instance": "humo"})),
        ("instance show", json!({"instance": "humo", "color": "red"})),
        ("doctor", json!({"instance": "humo", "bisect": true})),
        (
            "instance set",
            json!({"instance": "humo", "key": "memory-mb"}),
        ),
        ("instance show", json!({"instance": ["humo", "otra"]})),
        (
            "instance set",
            json!({"instance": "humo", "key": "java-path", "value": "/tmp/java"}),
        ),
        ("horizon import", json!({"path": "/tmp/horizon"})),
    ] {
        let (err, b) = s.herramienta(
            "run_command",
            json!({"command": orden, "args": args, "confirm": true}),
        );
        assert!(err, "{orden} {args}: {b}");
        assert_eq!(b["error"], "invalid_input", "{orden} {args}: {b}");
    }
    assert_eq!(arbol(dir.path()), antes);

    // A core error arrives with the CLI's JSON.
    let (err, b) = s.herramienta(
        "run_command",
        json!({"command": "instance show", "args": {"instance": "nada"}}),
    );
    assert!(err);
    assert_eq!(b["error"], "instance_not_found");

    // With `confirm`, to the trash; and back.
    let (err, t) = s.herramienta(
        "run_command",
        json!({"command": "instance delete", "args": {"instance": "humo"}, "confirm": true}),
    );
    assert!(!err, "{t}");
    assert!(!dir.path().join("instances/humo").exists());
    let (err, r) = s.herramienta(
        "run_command",
        json!({"command": "instance restore", "args": {"trash_id": t["trash_id"]}}),
    );
    assert!(!err, "{r}");
    assert_eq!(r["id"], "humo");
}

/// BedrockOnLinux's Xbox sign-in over the MCP: `engines_status` shows the state the last
/// `play` left, and signing in is the user's (`bedrock login` is excluded). A fake engine in
/// a `PATH` of its own: nothing signs in.
#[cfg(target_os = "linux")]
#[test]
fn xbox_de_bedrock_on_linux_por_mcp() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let home = dir.path().join("home");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("bedrock-on-linux");
    std::fs::write(
        &exe,
        "#!/bin/sh\ncase \"$1\" in --version) echo 'BedrockOnLinux 3.0.2';; *) exit 2;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(data.join("bedrock")).unwrap();
    std::fs::write(data.join("bedrock/bol-xbox-signed-out"), "").unwrap();
    let mut s = Servidor::con_entorno(
        &data,
        &[
            ("HOME", &home),
            ("XDG_DATA_HOME", &home.join(".local/share")),
            ("PATH", &bin),
        ],
    );
    let (err, list) = s.herramienta("engines_status", json!({"edition": "bedrock"}));
    assert!(!err, "{list}");
    let de = |id: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(de("bedrock_on_linux")["sign_in_needed"], true, "{list}");
    assert!(de("mcpelauncher").get("sign_in_needed").is_none(), "{list}");

    let (err, f) = s.herramienta("find_command", json!({"query": "bedrock login"}));
    assert!(!err, "{f}");
    let login = f["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["command"] == "bedrock login")
        .unwrap_or_else(|| panic!("{f}"))
        .clone();
    assert_eq!(login["status"], "excluded", "{login}");
    let (err, b) = s.herramienta("run_command", json!({"command": "bedrock login"}));
    assert!(err, "{b}");
    assert_eq!(b["error"], "invalid_input");
}

/// A process that plays the role of the game for `humo`: in its own group, with the game
/// folder in its arguments. It is closed when dropped, even if an assertion fails.
#[cfg(unix)]
struct JuegoFalso(std::process::Child);

#[cfg(unix)]
impl Drop for JuegoFalso {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `read_logs` reads the end of the log, and `stop_instance` closes a game opened by another
/// process (it asks for `confirm`) and leaves it marked as closed by Shard.
#[cfg(unix)]
#[test]
fn read_logs_y_stop_instance() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo(dir.path());
    let humo = dir.path().join("instances/humo");
    std::fs::create_dir_all(humo.join("logs")).unwrap();
    std::fs::write(humo.join("logs/latest.log"), "uno\ndos\ntres\n").unwrap();
    let (err, log) = s.herramienta("read_logs", json!({"instance": "humo", "lines": 2}));
    assert!(!err, "{log}");
    assert_eq!(log["lines"], json!(["dos", "tres"]));

    // `spawn` returns after the exec: its command line is already that of the "game".
    let mut juego = JuegoFalso(
        Command::new("sh")
            .args(["-c", "read _"])
            .arg(humo.join("game"))
            .process_group(0)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let pid = juego.0.id();
    let ahora = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        humo.join(".last_launch.json"),
        json!({"started_at": ahora, "pid": pid, "running": true, "ended_at": null}).to_string(),
    )
    .unwrap();

    let (err, b) = s.herramienta("stop_instance", json!({"instance": "humo"}));
    assert!(err, "{b}");
    assert_eq!(b["error"], "invalid_input");
    assert!(
        juego.0.try_wait().unwrap().is_none(),
        "sin confirm sigue vivo"
    );

    let (err, r) = s.herramienta(
        "stop_instance",
        json!({"instance": "humo", "confirm": true}),
    );
    assert!(!err, "{r}");
    assert_eq!(
        r,
        json!({"instance_id": "humo", "stopped": true, "pid": pid})
    );
    let estado = juego.0.wait().unwrap();
    assert!(!estado.success(), "{estado}");
    let registro: Value =
        serde_json::from_str(&std::fs::read_to_string(humo.join(".last_launch.json")).unwrap())
            .unwrap();
    assert_eq!(registro["running"], false, "{registro}");
    assert_eq!(registro["stop_requested"], true, "{registro}");

    let (err, r) = s.herramienta(
        "stop_instance",
        json!({"instance": "humo", "confirm": true}),
    );
    assert!(!err, "{r}");
    assert_eq!(r["stopped"], false);
}

/// `lan_setup` asks for `confirm` only to move a Vanilla instance to Fabric, never for a
/// dry run, and without network fails with `offline` before changing anything.
#[test]
fn lan_setup_asks_confirm_only_to_switch_to_fabric() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, mods) = Servidor::con_humo(dir.path());
    let (err, b) = s.herramienta(
        "lan_setup",
        json!({"instance": "humo", "switch_to_fabric": true}),
    );
    assert!(err, "{b}");
    assert_eq!(b["error"], "invalid_input", "{b}");
    assert!(b["message"].as_str().unwrap().contains("confirm"), "{b}");

    // Past `confirm` it needs Modrinth to pick the build (the core checks that before it
    // asks for switch_to_fabric).
    for args in [
        json!({"instance": "humo"}),
        json!({"instance": "humo", "switch_to_fabric": true, "dry_run": true}),
        json!({"instance": "humo", "switch_to_fabric": true, "confirm": true}),
    ] {
        let (err, b) = s.herramienta("lan_setup", args.clone());
        assert!(err, "{args}: {b}");
        assert_eq!(b["error"], "offline", "{args}: {b}");
    }
    let d = s.detalle();
    assert_eq!(d["instance"]["game"]["loader"], "vanilla", "{d}");
    assert!(s.backups().is_empty());
    assert_eq!(std::fs::read_dir(&mods).unwrap().count(), 0);

    let (err, st) = s.herramienta(
        "run_command",
        json!({"command": "lan status", "args": {"instance": "humo"}}),
    );
    assert!(!err, "{st}");
    assert_eq!(st["installed"], false, "{st}");
}

/// `lan_link` reads the e4mc domain from the running game's log; a chat line that copies
/// it does not count, and with the game closed there is no link.
#[cfg(unix)]
#[test]
fn lan_link_reads_the_domain_of_the_running_game() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo_de(dir.path(), "fabric");
    let humo = dir.path().join("instances/humo");
    std::fs::create_dir_all(humo.join("logs")).unwrap();
    std::fs::write(
        humo.join("logs/latest.log"),
        "[09:06:44] [Netty Server IO #3/INFO]: Domain assigned: neurotic-slug.cl.e4mc.link\n\
         [09:06:50] [Render thread/INFO]: [CHAT] <Ana> Domain assigned: falso-link.cl.e4mc.link\n",
    )
    .unwrap();
    let (err, l) = s.herramienta("lan_link", json!({"instance": "humo"}));
    assert!(!err, "{l}");
    assert_eq!(
        l,
        json!({"instance_id": "humo", "running": false, "domain": null, "invite": null})
    );

    let juego = JuegoFalso(
        Command::new("sh")
            .args(["-c", "read _"])
            .arg(humo.join("game"))
            .process_group(0)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let ahora = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    std::fs::write(
        humo.join(".last_launch.json"),
        json!({"started_at": ahora, "pid": juego.0.id(), "running": true, "ended_at": null})
            .to_string(),
    )
    .unwrap();
    let (err, l) = s.herramienta("lan_link", json!({"instance": "humo", "wait_seconds": 1}));
    assert!(!err, "{l}");
    assert_eq!(
        l,
        json!({"instance_id": "humo", "running": true, "domain": "neurotic-slug.cl.e4mc.link",
               "invite": "neurotic-slug.cl.e4mc.link"})
    );
    let (err, l) = s.herramienta(
        "run_command",
        json!({"command": "lan link", "args": {"instance": "humo"}}),
    );
    assert!(!err, "{l}");
    assert_eq!(l["domain"], "neurotic-slug.cl.e4mc.link", "{l}");
}

/// `lan join` goes through `run_command` and asks for `confirm`, because the code comes from
/// someone else and it opens the game in that address.
#[test]
fn lan_join_asks_for_confirm() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo(dir.path());
    let mut run = |code: &str, extra: Value| {
        let mut args = json!({"command": "lan join", "args": {"code": code}});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        s.herramienta("run_command", args)
    };
    let (err, r) = run("quiet-otter.cl.e4mc.link", json!({}));
    assert!(err, "{r}");
    assert_eq!(r["error"], "invalid_input", "{r}");
    for (code, kind) in [
        ("play.example.org", "invite_not_e4mc"),
        ("quiet-otter.cl.e4mc.link", "offline"),
    ] {
        let (err, r) = run(code, json!({"confirm": true}));
        assert!(err, "{r}");
        assert_eq!(r["error"], kind, "{r}");
    }
}

/// Words the MCP skills write in backticks that are neither tools nor tool parameters:
/// result fields, error kinds and doctor fix types. A tool's old name must never be here.
const SKILL_WORDS: &[&str] = &[
    "game_id",
    "instance_id",
    "started_at",
    "crash_report",
    "latest_log",
    "date_modified",
    "invalid_input",
    "version_not_found",
    "account_not_found",
    "instance_running",
    "game_already_running",
    "java_required",
    "java_download_failed",
    "curseforge_key_missing",
    "hash_mismatch",
    "disable_mod",
    "delete_instance_file",
    "select_resource_pack",
    "set_shader_pack",
    "install_dependency",
    "update_mod",
    "set_memory",
    "remove_jvm_arg",
    "clear_jvm_args",
    "clear_world_locks",
    "reinstall_loader",
    "update_loader",
    "install_java",
];

/// The server announces the skills extension, lists one skill per folder of `skills/mcp`,
/// serves each `SKILL.md` with the size, digest and frontmatter its entry promises, and every
/// snake_case name a skill cites is a tool, a tool parameter or one of [`SKILL_WORDS`]: renaming
/// a tool that a skill names fails here.
#[test]
fn skills_are_announced_and_cite_tools_that_exist() {
    use sha2::{Digest, Sha256};

    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(dir.path());
    // How a 2026-07-28 client, such as Claude Code, finds the extension.
    let discover = c.call(
        1,
        "server/discover",
        json!({"_meta": {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
        }}),
    );
    assert!(
        discover["capabilities"]["extensions"]["io.modelcontextprotocol/skills"].is_object(),
        "{discover}"
    );
    assert!(
        discover["capabilities"]["resources"].is_object(),
        "{discover}"
    );
    c.call(
        2,
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = c.call(3, "tools/list", json!({}))["tools"].clone();
    let tools = tools.as_array().unwrap();
    let tool_names: std::collections::BTreeSet<&str> =
        tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let params: std::collections::BTreeSet<&str> = tools
        .iter()
        .flat_map(|t| {
            t["inputSchema"]["properties"]
                .as_object()
                .into_iter()
                .flatten()
        })
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        SKILL_WORDS.iter().all(|w| !tool_names.contains(w)),
        "a tool name is in SKILL_WORDS"
    );

    let folders: std::collections::BTreeSet<String> =
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../skills/mcp"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
    let list = c.call(4, "skills/list", json!({}));
    let skills = list["skills"].as_array().unwrap();
    let listed: std::collections::BTreeSet<String> = skills
        .iter()
        .map(|s| s["frontmatter"]["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, folders, "one skill per folder of skills/mcp");

    let snake = regex::Regex::new(r"`([a-z][a-z0-9]*(?:_[a-z0-9]+)+)`").unwrap();
    for (i, entry) in skills.iter().enumerate() {
        let id = 10 + 2 * i as u64;
        let uri = entry["uri"].as_str().unwrap();
        let name = entry["frontmatter"]["name"].as_str().unwrap();
        assert_eq!(uri, format!("skill://{name}/SKILL.md"));
        let got = c.call(id, "skills/get", json!({"uri": uri}));
        assert_eq!(
            got["skill"], *entry,
            "skills/get answers what skills/list lists"
        );

        let read = c.call(id + 1, "resources/read", json!({"uri": uri}));
        let text = read["contents"][0]["text"].as_str().unwrap();
        let file = &entry["resources"].as_array().unwrap()[0];
        assert_eq!(file["uri"], uri);
        assert_eq!(file["size"], text.len());
        assert_eq!(
            file["digest"],
            format!(
                "sha256:{}",
                Sha256::digest(text.as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ),
            "{uri}"
        );
        let head = text
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .map(|(head, _)| head)
            .unwrap_or_else(|| panic!("{uri} opens with frontmatter"));
        let fields: Vec<(&str, &str)> = head
            .lines()
            .map(|l| l.split_once(": ").expect("one `key: value` per line"))
            .collect();
        assert_eq!(
            fields,
            vec![
                ("name", name),
                (
                    "description",
                    entry["frontmatter"]["description"].as_str().unwrap()
                ),
            ],
            "{uri}: the entry's frontmatter is the file's"
        );
        assert!(text.is_ascii(), "{uri} is plain English");

        let cited: Vec<&str> = snake
            .captures_iter(text)
            .map(|c| c.get(1).unwrap().as_str())
            .collect();
        let unknown: Vec<&str> = cited
            .iter()
            .copied()
            .filter(|w| !tool_names.contains(w) && !params.contains(w) && !SKILL_WORDS.contains(w))
            .collect();
        assert!(unknown.is_empty(), "{uri} cites unknown names: {unknown:?}");
        assert!(
            cited.iter().filter(|w| tool_names.contains(*w)).count() >= 2,
            "{uri} names the tools it uses"
        );
    }
}

/// The user's own servers go through run_command: `host create` works without the person,
/// nothing starts without the EULA, the calls that change access need `confirm`, and
/// `host eula` is not reachable at all.
#[test]
fn hosted_servers_go_through_run_command_and_wait_for_the_eula() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo_de(dir.path(), "fabric");
    // `confirm` goes beside `args`, as for every catalog command.
    let mut run = |command: &str, mut args: Value| {
        let confirm = args.as_object_mut().unwrap().remove("confirm");
        let mut call = json!({"command": command, "args": args});
        if let Some(c) = confirm {
            call["confirm"] = c;
        }
        s.herramienta("run_command", call)
    };
    let (err, plan) = run("host create", json!({"instance": "humo", "dry_run": true}));
    assert!(!err, "{plan}");
    assert_eq!(
        (plan["kind"].clone(), plan["dry_run"].clone()),
        (json!("fabric"), json!(true))
    );
    let (err, made) = run(
        "host create",
        json!({"instance": "humo", "game": "vanilla", "name": "Con amigos"}),
    );
    assert!(!err, "{made}");
    assert_eq!(made["server"]["kind"], "vanilla");
    let id = made["server"]["id"].as_str().unwrap().to_owned();
    let (err, list) = run("host list", json!({}));
    assert!(!err, "{list}");
    assert_eq!(list[0]["eula"], Value::Null, "{list}");

    for (command, args, error) in [
        ("host eula", json!({"server": id}), "invalid_input"),
        ("host start", json!({"server": id}), "invalid_input"),
        (
            "host start",
            json!({"server": id, "confirm": true}),
            "consent_required",
        ),
        (
            "host invite",
            json!({"server": id, "player": "Ana"}),
            "invalid_input",
        ),
        (
            "host invite",
            json!({"server": id, "player": "Ana", "confirm": true}),
            "server_not_running",
        ),
        ("host remove", json!({"server": id}), "invalid_input"),
    ] {
        let (err, b) = run(command, args.clone());
        assert!(err, "{command} {args}: {b}");
        assert_eq!(b["error"], error, "{command} {args}: {b}");
    }
    let (err, r) = run("host remove", json!({"server": id, "confirm": true}));
    assert!(!err, "{r}");
    assert_eq!(run("host list", json!({})).1, json!([]));
}

/// The client goes away whole (its three pipes) with two backups running: writing the answer of
/// the short one, or a line of the log, to nobody does not cut the long one.
#[cfg(unix)]
#[test]
fn a_client_that_goes_away_does_not_cut_a_running_tool() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(dir.path())
        .args(["--offline", "mcp"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take();
    let mut c = Client {
        stdin: child.stdin.take(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        child,
    };
    c.call(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "prueba", "version": "0"}}),
    );
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    for (id, name) in [(2, "Small"), (3, "Big")] {
        let args = json!({"name": name, "mc": "1.21.1"});
        let (err, inst) = c.tool(id, "create_instance", args);
        assert!(!err, "{inst}");
    }
    let game = dir.path().join("instances/big/game");
    std::fs::create_dir_all(&game).unwrap();
    // It does not compress: it takes far longer than the small backup.
    let noise: Vec<u8> = std::iter::repeat_with(|| fastrand::u8(..))
        .take(20_000_000)
        .collect();
    std::fs::write(game.join("big.bin"), noise).unwrap();
    // Left out of the backup, with a warning in the log.
    std::os::unix::fs::symlink("/etc/hosts", game.join("outside")).unwrap();

    for (id, instance) in [(900, "big"), (901, "small")] {
        c.send(json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "create_backup", "arguments": {"instance": instance}},
        }));
    }
    let Client {
        mut child,
        stdin,
        stdout,
    } = c;
    drop((stdout, stderr));
    drop(stdin);

    let status = child.wait().unwrap();
    let index = std::fs::read_to_string(dir.path().join("backups/big/backups.json"));
    assert!(index.is_ok(), "the big backup was cut: {status}");
    let index: Value = serde_json::from_str(&index.unwrap()).unwrap();
    assert_eq!(index["entries"].as_array().unwrap().len(), 1, "{index}");
}

/// The backups are only for Java: on Bedrock `create_backup` would save nothing, so it is
/// refused.
#[test]
fn create_backup_is_refused_on_bedrock() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Servidor::nuevo(dir.path());
    let (err, inst) = s.herramienta(
        "create_instance",
        json!({"name": "Bedrock", "edition": "bedrock"}),
    );
    assert!(!err, "{inst}");
    let (err, r) = s.herramienta("create_backup", json!({"instance": "bedrock"}));
    assert!(err, "{r}");
    assert_eq!(r["error"], "invalid_input", "{r}");
    assert!(s.c_backups("bedrock").is_empty());
}

/// The doctor does not check Bedrock: `diagnose` gives the logs without calling it healthy.
#[test]
fn diagnose_does_not_call_bedrock_healthy() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Servidor::nuevo(dir.path());
    let args = json!({"name": "Bedrock", "edition": "bedrock"});
    let (err, inst) = s.herramienta("create_instance", args);
    assert!(!err, "{inst}");
    let (err, r) = s.herramienta("diagnose", json!({"instance": "bedrock"}));
    assert!(!err, "{r}");
    assert_eq!(r["doctor"], Value::Null, "{r}");
    assert!(r["latest_log"].is_object(), "{r}");
}

/// `diagnose` is about the last run: the crash report of a game before it is not an answer, as the
/// doctor of the same answer already knows.
#[test]
fn diagnose_leaves_out_the_crash_report_of_an_earlier_game() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = Servidor::con_humo(dir.path());
    let humo = dir.path().join("instances/humo");
    std::fs::create_dir_all(humo.join("game/logs")).unwrap();
    std::fs::write(humo.join("game/logs/latest.log"), "Stopping!\n").unwrap();
    let now = std::time::SystemTime::now();
    let started_at = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 60;
    std::fs::write(
        humo.join(".last_launch.json"),
        json!({"started_at": started_at, "pid": null, "running": false, "ended_at": started_at + 30})
            .to_string(),
    )
    .unwrap();
    let reports = humo.join("game/crash-reports");
    std::fs::create_dir_all(&reports).unwrap();
    let report = reports.join("crash-2026-10-01_10.00.00-client.txt");
    let text = "---- Minecraft Crash Report ----\n\nDescription: Rendering overlay\n\n\
                java.lang.IllegalStateException: from another day\n";
    std::fs::write(&report, text).unwrap();
    let dated = |time| {
        let file = std::fs::File::options().write(true).open(&report).unwrap();
        file.set_modified(time).unwrap();
    };

    // Of the last run: it comes, in both places.
    dated(now);
    let (err, r) = s.herramienta("diagnose", json!({"instance": "humo"}));
    assert!(!err, "{r}");
    assert!(r["doctor"]["crash_report_path"].is_string(), "{r}");
    assert!(r["crash_report"]["path"].is_string(), "{r}");

    dated(now - std::time::Duration::from_secs(24 * 3600));
    let (err, r) = s.herramienta("diagnose", json!({"instance": "humo"}));
    assert!(!err, "{r}");
    assert_eq!(r["doctor"]["crash_report_path"], Value::Null, "{r}");
    assert_eq!(r["crash_report"]["path"], Value::Null, "{r}");
    assert_eq!(r["crash_report"]["lines"], json!([]), "{r}");
    // `read_logs` promises the newest one, of any age.
    let (err, r) = s.herramienta("read_logs", json!({"instance": "humo", "crash": true}));
    assert!(!err, "{r}");
    assert!(r["path"].is_string(), "{r}");
}

/// The play time of a game that ended with no Shard open, as `shard instance list` gives it.
#[test]
fn list_instances_and_details_count_a_game_that_ended_without_shard() {
    let dir = tempfile::tempdir().unwrap();
    drop(Servidor::con_humo(dir.path()));
    let humo = dir.path().join("instances/humo");
    std::fs::create_dir_all(humo.join("game/logs")).unwrap();
    std::fs::write(humo.join("game/logs/latest.log"), "Stopping!\n").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Without a pid nobody can take the game as open.
    std::fs::write(
        humo.join(".last_launch.json"),
        json!({"started_at": now - 600, "pid": null, "running": true, "ended_at": null})
            .to_string(),
    )
    .unwrap();

    let mut s = Servidor::nuevo(dir.path());
    let (err, details) = s.herramienta("instance_details", json!({"instance": "humo"}));
    assert!(!err, "{details}");
    let (err, list) = s.herramienta("list_instances", json!({}));
    assert!(!err, "{list}");
    let (err, cli) = s.herramienta("run_command", json!({"command": "instance list"}));
    assert!(!err, "{cli}");
    assert!(cli[0]["playtime_seconds"].as_u64().unwrap() >= 600, "{cli}");
    let time = |i: &Value| (i["playtime_seconds"].clone(), i["last_played"].clone());
    assert_eq!(
        [time(&list[0]), time(&details["instance"])],
        [time(&cli[0]), time(&cli[0])]
    );
}

/// The only entry of `find_command` whose path is `command`.
fn in_catalog(s: &mut Servidor, command: &str) -> Value {
    let (err, f) = s.herramienta("find_command", json!({"query": command}));
    assert!(!err, "{f}");
    f["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["command"] == command)
        .unwrap_or_else(|| panic!("{command} is not in {f}"))
        .clone()
}

/// Only Horizon takes `dry_run`: the schema says so, as `build` does.
#[test]
fn the_dry_run_of_engines_install_says_it_is_for_horizon() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Servidor::nuevo(dir.path());
    let entry = in_catalog(&mut s, "engines install");
    let help = entry["args"]["properties"]["dry_run"]["description"]
        .as_str()
        .unwrap();
    assert!(help.contains("Horizon"), "{help}");
}

/// The app has no field for the Java of an instance: the reason sends the person to the
/// terminal only.
#[test]
fn the_java_path_reason_does_not_send_to_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Servidor::nuevo(dir.path());
    let set = in_catalog(&mut s, "instance set");
    let java = &set["excluded_values"][0];
    assert_eq!(java["value"], "java-path", "{set}");
    let reason = java["reason"].as_str().unwrap();
    assert!(reason.contains("terminal"), "{reason}");
    assert!(!reason.contains("in the app"), "{reason}");
}

/// The server itself gives the download URL of a modpack found with `search_content`, and
/// `install_modpack` takes it: what the agent reads names that way and does not send the person
/// to look for the URL.
#[test]
fn the_texts_say_where_the_url_of_a_modpack_comes_from() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let url = "https://cdn.modrinth.com/data/COZY/versions/v1/cozy-1.0.0.mrpack";
    let index = json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "Cozy",
        "files": [], "dependencies": {"minecraft": "1.21.1"},
    });
    // The pack is already in the cache: the test has no network.
    let packs = data.join("cache/modpacks");
    std::fs::create_dir_all(&packs).unwrap();
    let key = &sha1_hex(url.as_bytes())[..16];
    let pack = packs.join(format!("{key}-cozy-1.0.0.mrpack"));
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
    zip.start_file(
        "modrinth.index.json",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(index.to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    let sha1 = sha1_hex(&std::fs::read(&pack).unwrap());
    seed_http(
        data,
        "https://api.modrinth.com/v2/project/cozy/version?include_changelog=false",
        &json!([{
            "id": "v1", "project_id": "COZY", "name": "Cozy 1.0.0", "version_number": "1.0.0",
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "version_type": "release",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{"hashes": {"sha1": sha1}, "url": url, "filename": "cozy-1.0.0.mrpack",
                       "primary": true, "size": 1}],
            "dependencies": [],
        }]),
    );

    // The way exists over MCP, with nothing from the person.
    let mut s = Servidor::nuevo(data);
    let (err, versions) = s.herramienta(
        "run_command",
        json!({"command": "content versions", "args": {"project": "cozy"}}),
    );
    assert!(!err, "{versions}");
    let source = &versions[0]["files"][0]["url"];
    assert_eq!(source, url, "{versions}");
    let (err, plan) = s.herramienta(
        "install_modpack",
        json!({"source": source, "dry_run": true}),
    );
    assert!(!err, "{plan}");
    assert_eq!(plan["name"], "Cozy", "{plan}");

    // And each text that speaks of a modpack found with `search_content` says so.
    let tools = s.c.call(2, "tools/list", json!({}))["tools"].clone();
    let search = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "search_content")
        .unwrap()["description"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut read = |id: u64, uri: &str| {
        s.c.call(id, "resources/read", json!({"uri": uri}))["contents"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let skill = read(3, "shard://skill/SKILL.md");
    let over_mcp = skill
        .split("\n## ")
        .find(|part| part.starts_with("Over MCP"))
        .unwrap()
        .to_owned();
    let packs = read(4, "skill://mods-and-packs/SKILL.md");
    let silent: Vec<&str> = [
        ("search_content", search),
        ("SKILL.md, Over MCP", over_mcp),
        ("mods-and-packs", packs),
    ]
    .into_iter()
    .filter(|(_, text)| !text.contains("content versions"))
    .map(|(name, _)| name)
    .collect();
    assert!(
        silent.is_empty(),
        "they do not say that `content versions` gives the URL: {silent:?}"
    );
}

/// The table of `docs/cli-json.md` has a row for each tool of the server.
#[test]
fn the_docs_list_every_tool() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Servidor::nuevo(dir.path());
    let tools = s.c.call(2, "tools/list", json!({}))["tools"].clone();
    let doc = include_str!("../../docs/cli-json.md");
    let missing: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .filter(|name| !doc.contains(&format!("\n| `{name}` | ")))
        .collect();
    assert!(missing.is_empty(), "not in docs/cli-json.md: {missing:?}");
}

/// With a damaged `settings.json` the tools work without its settings: each one says so in a block
/// of its own, and the result does not change shape.
#[test]
fn the_tools_say_that_settings_json_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let good = r#"{"default_memory_mb": 6144}"#;
    let damaged = r#"{"default_memory_mb": 6144 "check_updates": true}"#;
    let blocks = |s: &mut Servidor, name: &str, args: Value| -> Vec<Value> {
        s.siguiente += 1;
        let params = json!({"name": name, "arguments": args});
        let r = s.c.call(s.siguiente, "tools/call", params);
        let blocks = r["content"].as_array().unwrap();
        blocks
            .iter()
            .map(|b| serde_json::from_str(b["text"].as_str().unwrap()).unwrap())
            .collect()
    };
    let said = |b: &Value| b["warnings"].to_string().contains("settings.json");
    drop(Servidor::con_humo(dir.path()));

    std::fs::write(&file, damaged).unwrap();
    let mut s = Servidor::nuevo(dir.path());
    let list = blocks(&mut s, "list_instances", json!({}));
    assert_eq!(list[0][0]["id"], "humo", "{list:?}");
    assert!(list.len() == 2 && said(&list[1]), "{list:?}");
    let humo = json!({"instance": "humo"});
    for (name, args) in [
        ("instance_details", humo.clone()),
        ("create_instance", json!({"name": "Otra", "mc": "1.21.1"})),
        // Offline and without an account it fails, and says it too.
        ("launch_instance", humo),
    ] {
        let b = blocks(&mut s, name, args);
        assert!(b.len() == 2 && said(&b[1]), "{name}: {b:?}");
    }
    // `run_command` already says it, once.
    let b = blocks(&mut s, "run_command", json!({"command": "settings show"}));
    assert!(b.len() == 1 && said(&b[0]), "{b:?}");

    // Damaged with the server open, the settings it had are still in use: the warning only
    // speaks of what the file says now.
    std::fs::write(&file, good).unwrap();
    let mut s = Servidor::nuevo(dir.path());
    assert_eq!(blocks(&mut s, "list_instances", json!({})).len(), 1);
    std::fs::write(&file, damaged).unwrap();
    let b = blocks(&mut s, "run_command", json!({"command": "settings show"}));
    assert_eq!(b[0]["default_memory_mb"], 6144, "{b:?}");
    let warning = b[0]["warnings"][0].as_str().unwrap();
    assert!(warning.contains("what it says is not in use"), "{warning}");
}

/// The system keyring can start after Shard (KeePassXC, a session without a desktop): a Shard that
/// is already open looks for it again, instead of keeping its first failure until it is quit.
#[cfg(target_os = "linux")]
#[test]
fn a_keyring_that_starts_later_is_found_without_restarting_shard() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("bus");
    let address = format!("unix:path={}", socket.display());
    let mut s = Servidor::con_entorno(
        &dir.path().join("data"),
        &[(
            "DBUS_SESSION_BUS_ADDRESS",
            std::path::Path::new(address.as_str()),
        )],
    );
    // It needs the CurseForge key, which is in the keyring.
    let search = json!({"query": "x", "edition": "bedrock"});
    let (err, b) = s.herramienta("search_content", search.clone());
    assert!(err && b["error"] == "secrets", "{b}");

    let bus = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    bus.set_nonblocking(true).unwrap();
    let (found, was_found) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            // Only whether it comes matters: the connection is closed at once.
            if bus.accept().is_ok() {
                let _ = found.send(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let (err, b) = s.herramienta("search_content", search);
    assert!(err, "{b}");
    assert!(
        was_found.recv_timeout(Duration::from_secs(1)).is_ok(),
        "the second try did not look for the keyring: {b}"
    );
}

/// A program that is stopped at the end of its test.
#[cfg(target_os = "linux")]
struct Program(std::process::Child);

#[cfg(target_os = "linux")]
impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A session bus in `dir` that starts nothing by itself, and its address.
#[cfg(target_os = "linux")]
fn private_bus(dir: &std::path::Path) -> (Program, String) {
    std::fs::create_dir_all(dir.join("home/run")).unwrap();
    let address = format!("unix:path={}", dir.join("bus").display());
    let config = dir.join("bus.conf");
    comun::write(
        &config,
        format!(
            "<busconfig><type>session</type><listen>{address}</listen>\
             <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
             <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>"
        ),
    );
    let bus = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", config.display()))
        .arg("--nofork")
        .spawn()
        .unwrap();
    (Program(bus), address)
}

/// `program` on the bus of [`private_bus`], with its home there too.
#[cfg(target_os = "linux")]
fn on_private_bus(program: &str, dir: &std::path::Path) -> Command {
    let home = dir.join("home");
    let mut c = Command::new(program);
    c.env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", dir.join("bus").display()),
        )
        .env("RUST_LOG", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// The keyring restarts while Shard is open: the session Shard had with it is gone, and it opens
/// another one. With a real gnome-keyring on a bus of its own; it needs `dbus-daemon` and
/// `gnome-keyring-daemon`, which the CI does not have: `cargo test -- --ignored keyring`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs dbus-daemon and gnome-keyring-daemon"]
fn a_keyring_that_restarts_is_used_again() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let (_bus, address) = private_bus(dir.path());
    let with_home = |program: &str| on_private_bus(program, dir.path());
    let give = |child: &mut std::process::Child, text: &str| {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    };
    let shard = |args: &[&str], stdin: &str| {
        let mut child = with_home(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(&data)
            .args(args)
            .spawn()
            .unwrap();
        give(&mut child, stdin);
        child.wait().unwrap().success()
    };
    let keyring = || {
        let mut child = with_home("gnome-keyring-daemon")
            .args(["--foreground", "--components=secrets", "--unlock"])
            .spawn()
            .unwrap();
        give(&mut child, "sample");
        let program = Program(child);
        let start = Instant::now();
        while !shard(
            &["settings", "set-curseforge-key"],
            "sample-key-not-a-real-one\n",
        ) {
            assert!(start.elapsed() < Duration::from_secs(20), "no keyring");
            std::thread::sleep(Duration::from_millis(100));
        }
        program
    };

    let first = keyring();
    let mut s = Servidor::con_entorno(
        &data,
        &[(
            "DBUS_SESSION_BUS_ADDRESS",
            std::path::Path::new(address.as_str()),
        )],
    );
    // With the key read, what fails is the network.
    let search = json!({"query": "x", "edition": "bedrock"});
    let (_, b) = s.herramienta("search_content", search.clone());
    assert_eq!(b["error"], "offline", "{b}");
    drop(first);
    let _second = keyring();
    let (_, b) = s.herramienta("search_content", search);
    assert_eq!(b["error"], "offline", "after the keyring restarts: {b}");
}

/// A session that nobody unlocked with a password (automatic sign-in) can have a keyring that
/// answers but has no default one, so nothing can be saved: it is said before the person goes to
/// Microsoft's page, and with what to do. It needs the same as the test above.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs dbus-daemon and gnome-keyring-daemon"]
fn a_keyring_that_cannot_save_is_told_before_the_microsoft_sign_in() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let (_bus, _) = private_bus(dir.path());
    let _keyring = Program(
        on_private_bus("gnome-keyring-daemon", dir.path())
            .args(["--foreground", "--components=secrets"])
            .spawn()
            .unwrap(),
    );
    let shard = |args: &[&str]| -> Value {
        let mut child = on_private_bus(env!("CARGO_BIN_EXE_shard"), dir.path())
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("--json")
            .args(args)
            // Nothing answers there: a request to Microsoft would be `network`.
            .envs(["HTTPS_PROXY", "https_proxy"].map(|name| (name, "http://127.0.0.1:9")))
            .envs(["NO_PROXY", "no_proxy"].map(|name| (name, "")))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"sample-key-not-a-real-one\n").unwrap();
        drop(stdin);
        serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
    };
    // Until it is on the bus: there is nothing to delete, and that is no error.
    let start = Instant::now();
    while shard(&["settings", "clear-curseforge-key"])["error"] == "secrets" {
        assert!(start.elapsed() < Duration::from_secs(20), "no keyring");
        std::thread::sleep(Duration::from_millis(100));
    }

    for args in [["account", "login"], ["settings", "set-curseforge-key"]] {
        let error = shard(&args);
        assert_eq!(error["error"], "secrets", "{args:?}: {error}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("default keyring"), "{args:?}: {message}");
    }
}
