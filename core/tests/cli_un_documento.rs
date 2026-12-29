//! `shard <orden> --json` writes a single JSON document to stdout, whether result or
//! error (docs/cli-json.md), and its `exit_code` is the process exit code.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

fn shard(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json"])
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .expect("arranca shard")
}

/// The JSON documents in the text; fails if what is left over is not JSON.
fn documentos(stdout: &str) -> Vec<Value> {
    serde_json::Deserializer::from_str(stdout)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| panic!("stdout no es JSON ({e}):\n{stdout}"))
}

/// The `error` values that the exit code table in docs/cli-json.md assigns to each
/// code: the document acts as the specification.
fn errores_por_codigo() -> Vec<(i32, Vec<String>)> {
    let doc = include_str!("../../docs/cli-json.md");
    let tabla = doc.split("## Exit codes").nth(1).expect("tabla de códigos");
    tabla
        .lines()
        .filter_map(|l| {
            let celdas: Vec<&str> = l.split('|').map(str::trim).collect();
            let codigo = celdas.get(1)?.parse().ok()?;
            let errores = celdas
                .get(3)?
                .split('`')
                .skip(1)
                .step_by(2)
                .map(str::to_owned)
                .collect();
            Some((codigo, errores))
        })
        .collect()
}

/// What is required of every invocation: a document and, if it fails, an error from the
/// table whose `exit_code` is the process exit code. Returns the document.
fn un_documento(data: &Path, args: &[&str]) -> Value {
    let out = shard(data, args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let code = out.status.code().expect("código de salida");
    let docs = documentos(&stdout);
    assert_eq!(
        docs.len(),
        1,
        "`shard {} --json` dio {} documentos en stdout:\n{stdout}",
        args.join(" "),
        docs.len()
    );
    let doc = docs.into_iter().next().unwrap();
    if code == 0 {
        assert!(
            !(doc["error"].is_string() && doc["exit_code"].is_number()),
            "salió con 0 pero stdout es un error: {doc}"
        );
        return doc;
    }
    let error = doc["error"].as_str().unwrap_or_default();
    assert_eq!(
        doc["exit_code"],
        code,
        "`shard {}`: exit_code distinto del código del proceso:\n{doc}",
        args.join(" ")
    );
    let tabla = errores_por_codigo();
    let (_, esperados) = tabla
        .iter()
        .find(|(c, _)| *c == code)
        .unwrap_or_else(|| panic!("el código {code} no está en docs/cli-json.md:\n{doc}"));
    assert!(
        esperados.iter().any(|e| e == error) || (code == 6 && error.starts_with("auth")),
        "`error` {error:?} no pertenece al código {code} de docs/cli-json.md ({esperados:?})"
    );
    for campo in ["message", "detail"] {
        assert!(doc[campo].is_string(), "falta {campo}: {doc}");
    }
    // `candidates` only in ambiguous_instance; `cause` only in network, http or disk.
    assert_eq!(
        doc.get("candidates").is_some(),
        error == "ambiguous_instance"
    );
    if doc.get("cause").is_some() {
        assert!(["network", "http_status", "io"].contains(&error), "{doc}");
    }
    doc
}

#[test]
fn las_ordenes_sin_red_dan_un_solo_documento() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    // First what sets the stage (it must also give a document).
    for args in [
        &["account", "add-offline", "Jugador"][..],
        &["instance", "create", "Uno", "--mc", "1.21.1"],
        &["instance", "create", "uno-bis", "--mc", "1.21.1"],
    ] {
        un_documento(data, args);
    }
    let tabla: &[(&[&str], i32)] = &[
        (&["paths"], 0),
        (&["settings", "show"], 0),
        (&["settings", "set", "default-memory-mb", "2048"], 0),
        (&["settings", "set", "default-memory-mb", "abc"], 2),
        (&["account", "list"], 0),
        (&["account", "use", "nadie"], 3),
        (&["account", "remove", "nadie"], 3),
        (&["instance", "list"], 0),
        (&["instance", "show", "uno"], 0),
        (&["instance", "show", "nada"], 3),
        (&["instance", "set", "uno", "memory-mb", "3000"], 0),
        (&["instance", "set", "uno", "memory-mb", "mucho"], 2),
        (&["instance", "update-loader", "uno"], 2),
        (&["instance", "update-loader", "nada"], 3),
        // Vanilla has no mods to upgrade; and without a network there is no plan.
        (&["instance", "upgrade", "uno", "--dry-run"], 2),
        (&["instance", "upgrade", "nada"], 3),
        (&["instance", "trash"], 0),
        (&["logs", "uno"], 0),
        (&["logs", "nada"], 3),
        (&["backup", "list", "uno"], 0),
        (&["backup", "create", "uno"], 0),
        (&["backup", "list", "uno"], 0),
        (&["world", "list", "uno"], 0),
        (&["content", "list", "uno"], 0),
        (&["content", "updates", "uno"], 0),
        (&["content", "install", "uno", "sodium", "--dry-run"], 5),
        (&["screenshot", "list", "uno"], 0),
        (&["doctor", "uno"], 0),
        (&["doctor", "nada"], 3),
        (&["skill", "show"], 0),
        (&["java", "list"], 0),
        (&["version", "list"], 5),
        (&["loader", "versions", "fabric", "1.21.1"], 5),
        (&["launch", "uno", "--print"], 5),
        (&["launch", "nada", "--print"], 3),
        // Before looking for the engine: the same on every system.
        (&["bedrock", "login"], 5),
        (&["update"], 5),
    ];
    for (args, esperado) in tabla {
        let doc = un_documento(data, args);
        let code = doc["exit_code"].as_i64().unwrap_or(0);
        assert_eq!(
            code,
            i64::from(*esperado),
            "shard {}: {doc}",
            args.join(" ")
        );
    }
    // Two instances that match a prefix: ambiguous, with its candidates.
    let doc = un_documento(data, &["instance", "show", "un"]);
    assert_eq!(doc["error"], "ambiguous_instance", "{doc}");
}

/// A system timer only sees the exit code: with 0, nobody learns that there are no new backups.
#[test]
fn a_scheduled_backup_that_fails_is_not_a_success() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    un_documento(data, &["instance", "create", "Uno", "--mc", "1.21.1"]);
    un_documento(data, &["instance", "create", "Dos", "--mc", "1.21.1"]);
    un_documento(data, &["backup", "auto", "uno", "--enable"]);
    un_documento(data, &["backup", "auto", "dos", "--enable"]);
    // A file where the folder of its backups goes: the backup cannot be written.
    let backups = data.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(backups.join("uno"), b"").unwrap();
    // By hand, it is an error.
    let by_hand = un_documento(data, &["backup", "create", "uno"]);
    assert_eq!(by_hand["exit_code"], 1, "{by_hand}");

    let out = shard(data, &["backup", "run-scheduler"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    let docs = documentos(&stdout);
    assert_eq!(docs.len(), 1, "{stdout}");
    // The backups that were made are not lost.
    let made = un_documento(data, &["backup", "list", "dos"]);
    let id = made[0]["id"].as_str().expect("the backup of the other one");
    let warnings = docs[0]["warnings"].to_string();
    assert!(
        warnings.contains(&format!("dos: backup {id}")) && warnings.contains("uno: "),
        "{warnings}"
    );
}

/// A folder of instances that cannot be read is not one where no instance needs a backup.
#[test]
fn a_scheduled_pass_that_cannot_read_the_instances_is_not_nothing_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    un_documento(data, &["instance", "create", "Uno", "--mc", "1.21.1"]);
    un_documento(data, &["backup", "auto", "uno", "--enable"]);

    // One that cannot be read is told. A loose file is no instance.
    let instances = data.join("instances");
    let json = instances.join("uno/instance.json");
    let good = std::fs::read(&json).unwrap();
    std::fs::write(&json, b"{").unwrap();
    std::fs::write(instances.join(".DS_Store"), b"x").unwrap();
    let out = shard(data, &["backup", "run-scheduler"]);
    let told = String::from_utf8_lossy(&out.stderr);
    assert!(
        told.contains("warnings") && told.contains("instance.json"),
        "{told:?}"
    );
    assert!(!told.contains(".DS_Store"), "{told:?}");
    std::fs::write(&json, good).unwrap();

    // The folder is a link to a disk that is not connected.
    #[cfg(unix)]
    {
        let aside = data.join("aside");
        std::fs::rename(&instances, &aside).unwrap();
        std::os::unix::fs::symlink(data.join("unplugged"), &instances).unwrap();
        for order in [&["instance", "list"], &["backup", "run-scheduler"]] {
            let doc = un_documento(data, order);
            assert_eq!(doc["error"], "io", "shard {}: {doc}", order.join(" "));
        }
        std::fs::remove_file(&instances).unwrap();
        std::fs::rename(&aside, &instances).unwrap();
    }

    // With everything back, the pass makes the backup that was due all along.
    let made = un_documento(data, &["backup", "run-scheduler"]);
    assert_eq!(made[0]["instance"], "uno", "{made}");
}
