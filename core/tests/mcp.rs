//! Humo de `shard mcp`: JSON-RPC por stdio como lo habla un cliente MCP.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

struct Client {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Client {
    fn start(data: &std::path::Path) -> Self {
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
            .expect("arranca shard mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Client {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Envía una petición y devuelve su `result` (salta notificaciones).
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
    c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = c.call(2, "tools/list", json!({}))["tools"].clone();
    let tools = tools.as_array().unwrap();
    assert!((10..=12).contains(&tools.len()), "{}", tools.len());
    let get = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("falta {name}"))
    };
    // Las de lectura lo dicen; las que cambian una instancia, también.
    for name in ["list_instances", "instance_details", "search_content"] {
        assert_eq!(get(name)["annotations"]["readOnlyHint"], true, "{name}");
    }
    for name in [
        "install_content",
        "update_content",
        "set_content_enabled",
        "apply_fix",
        "restore_backup",
        // Restaura una bisección a medias: reactiva mods y pisa config/.
        "diagnose",
    ] {
        assert_eq!(get(name)["annotations"]["destructiveHint"], true, "{name}");
        assert_eq!(get(name)["annotations"]["readOnlyHint"], false, "{name}");
    }
    assert!(get("install_content")["inputSchema"]["properties"]["dry_run"].is_object());

    // Lectura: sin instancias, lista vacía.
    let (err, list) = c.tool(3, "list_instances", json!({}));
    assert!(!err);
    assert_eq!(list, json!([]));

    // Escritura aditiva (offline: crea con aviso) y lectura de detalle.
    let (err, inst) = c.tool(
        4,
        "create_instance",
        json!({"name": "Humo", "mc": "1.21.1", "loader": "fabric"}),
    );
    assert!(!err, "{inst}");
    assert_eq!(inst["id"], "humo");
    let (err, details) = c.tool(5, "instance_details", json!({"instance": "humo"}));
    assert!(!err);
    assert_eq!(details["content"], json!([]));

    // Escritura sobre una instancia existente: backup antes, y se puede deshacer.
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
    assert!(mods.join("estorbo.jar.disabled").is_file());
    assert!(!mods.join("estorbo.jar").exists());

    let (err, back) = c.tool(
        11,
        "restore_backup",
        json!({"instance": "humo", "backup_id": first}),
    );
    assert!(!err, "{back}");
    assert_ne!(
        back["backup"]["id"],
        json!(first),
        "guarda el estado actual antes"
    );
    assert!(mods.join("estorbo.jar").is_file());
    let (_, details) = c.tool(12, "instance_details", json!({"instance": "humo"}));
    assert_eq!(details["backups"].as_array().unwrap().len(), 2);

    // Una llamada que no cambia nada no deja otro backup (son zips de toda la
    // instancia y los manuales no rotan).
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
        json!({"instance": "humo", "backup_id": "backup-1"}),
    );
    assert!(err);
    let (_, details) = c.tool(16, "instance_details", json!({"instance": "humo"}));
    assert_eq!(details["backups"].as_array().unwrap().len(), 2);

    // Un error del núcleo vuelve como resultado con isError y el mismo JSON que la CLI.
    let (err, body) = c.tool(6, "diagnose", json!({"instance": "nada"}));
    assert!(err);
    assert_eq!(body["error"], "instance_not_found");

    // La skill, como recurso.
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

    drop(c.stdin);
    let status = c.child.wait().unwrap();
    assert!(status.success(), "{status}");
}

/// Si el cliente cierra con una herramienta en curso, el servidor la termina
/// antes de salir. rmcp solo espera 5 s, así que hace falta una operación más
/// larga: el backup de 60 MB aleatorios tarda ~9 s en debug. En una máquina
/// más rápida no reproduce el fallo; por lento queda fuera de la tanda normal.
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
    drop(c.stdin);
    let status = c.child.wait().unwrap();
    assert!(status.success(), "{status}");
    assert!(mods.join("a.jar.disabled").is_file(), "se cortó a medias");
    assert!(dir.path().join("backups/humo/backups.json").is_file());
}

/// Si la operación falla después del backup, el error lleva el backup para
/// poder volver atrás.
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
    // El zip se estropea: la restauración falla después de hacer el backup previo.
    std::fs::write(
        dir.path().join(format!("backups/humo/{first}.zip")),
        b"no es un zip",
    )
    .unwrap();

    let (err, body) = c.tool(
        4,
        "restore_backup",
        json!({"instance": "humo", "backup_id": first}),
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
