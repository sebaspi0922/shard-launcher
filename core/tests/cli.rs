//! La CLI vista desde fuera, como la usa un agente: `--json`, códigos de
//! salida y avisos. Todo con `--offline` y un directorio de datos temporal.

use std::path::Path;
use std::process::Command;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Cada caso lanza procesos: semilla fija (CI determinista) y pocos casos.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 256,
        ..Config::default()
    }
}

struct Run {
    code: i32,
    json: Value,
    stderr: String,
}

fn shard(data: &Path, args: &[&str]) -> Run {
    run(data, args, None)
}

/// `bin` se antepone al PATH (programas falsos).
fn run(data: &Path, args: &[&str], bin: Option<&Path>) -> Run {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json"])
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off");
    if let Some(bin) = bin {
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        cmd.env("PATH", std::env::join_paths(paths).unwrap());
    }
    let out = cmd.output().expect("arranca shard");
    let stdout = String::from_utf8_lossy(&out.stdout);
    Run {
        code: out.status.code().expect("código de salida"),
        json: serde_json::from_str(&stdout).unwrap_or(Value::Null),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Deja en la caché HTTP un manifiesto de versiones con solo 1.21.1.
fn seed_manifest(data: &Path) {
    let url = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
    let body = json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{"id": "1.21.1", "type": "release", "url": "https://example.invalid/1.21.1.json"}],
    });
    let entry = json!({
        "url": url, "etag": null, "last_modified": null,
        "fetched_at": 0, "body": body.to_string(),
    });
    let hash = hex::encode(Sha256::digest(url.as_bytes()));
    let dir = data.join("cache").join("http");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{}.json", &hash[..32])), entry.to_string()).unwrap();
}

#[test]
fn nombres_repetidos_dan_ambigua_y_codigos_por_clase() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    // Sin manifiesto (offline y sin caché): se crea, con el aviso dentro del JSON.
    let a = shard(data, &["instance", "create", "Mismo", "--mc", "1.21.1"]);
    assert_eq!(a.code, 0, "{}", a.stderr);
    assert_eq!(a.json["id"], "mismo");
    let warnings = a.json["warnings"].as_array().expect("warnings");
    assert!(
        warnings[0].as_str().unwrap().contains("1.21.1"),
        "{warnings:?}"
    );

    let b = shard(data, &["instance", "create", "mismo", "--mc", "1.21.1"]);
    assert_eq!(b.code, 0, "{}", b.stderr);
    assert_eq!(b.json["id"], "mismo-2");

    let amb = shard(data, &["instance", "show", "Mismo"]);
    assert_eq!(amb.code, 4);
    assert_eq!(amb.json["error"], "ambiguous_instance");
    assert_eq!(amb.json["exit_code"], 4);
    assert_eq!(amb.json["candidates"].as_array().unwrap().len(), 2);
    // El id exacto sigue funcionando.
    assert_eq!(shard(data, &["instance", "show", "mismo-2"]).code, 0);

    let missing = shard(data, &["instance", "show", "nada"]);
    assert_eq!(missing.code, 3);
    assert_eq!(missing.json["error"], "instance_not_found");

    let bad = shard(
        data,
        &[
            "instance", "create", "X", "--mc", "1.21.1", "--loader", "foo",
        ],
    );
    assert_eq!(bad.code, 2);
    assert_eq!(bad.json["error"], "invalid_input");

    // Uso incorrecto de los argumentos: clap también sale con 2.
    let usage = shard(data, &["content", "updates", "mismo-2", "--dry-run"]);
    assert_eq!(usage.code, 2);

    // Sin red ni caché de Modrinth: clase «red».
    let net = shard(
        data,
        &["content", "install", "mismo-2", "sodium", "--dry-run"],
    );
    assert_eq!(net.code, 5, "{} {}", net.json, net.stderr);
    assert_eq!(net.json["error"], "offline");
}

#[test]
fn instance_create_valida_la_version_de_minecraft() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);

    // Anterior a la última del manifiesto y no está: no existe.
    let bad = shard(data, &["instance", "create", "Rara", "--mc", "1.20.9"]);
    assert_eq!(bad.code, 3);
    assert_eq!(bad.json["error"], "version_not_found");
    assert_eq!(shard(data, &["instance", "list"]).json, json!([]));

    // Posterior a la última que conoce la caché: sin red puede existir ya, así
    // que se crea con un aviso.
    let newer = shard(data, &["instance", "create", "Nueva", "--mc", "1.21.2"]);
    assert_eq!(newer.code, 0, "{} {}", newer.json, newer.stderr);
    let warnings = newer.json["warnings"].as_array().expect("warnings");
    assert!(
        warnings[0].as_str().unwrap().contains("1.21.2"),
        "{warnings:?}"
    );

    let ok = shard(data, &["instance", "create", "Buena", "--mc", "1.21.1"]);
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert!(ok.json.get("warnings").is_none(), "{}", ok.json);
}

#[test]
fn instance_set_mc_y_loader_sueltan_la_version_del_loader() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let ver = |id: &str| {
        let r = shard(data, &["instance", "show", id]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        r.json["game"].clone()
    };
    let c = shard(
        data,
        &[
            "instance",
            "create",
            "Pack",
            "--mc",
            "1.21.1",
            "--loader",
            "neoforge",
            "--loader-version",
            "21.1.77",
        ],
    );
    assert_eq!(c.code, 0, "{}", c.stderr);

    // Otra mc con la versión de la anterior no vale: la CLI la suelta (la más reciente).
    let r = shard(data, &["instance", "set", "pack", "mc", "1.21.4"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(
        ver("pack"),
        json!({"mc": "1.21.4", "loader": "neoforge", "loader_version": null})
    );

    // Fijar una versión de esa mc sí se guarda; una de otra, no, y no cambia nada.
    let r = shard(
        data,
        &["instance", "set", "pack", "loader-version", "21.4.9"],
    );
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let r = shard(
        data,
        &["instance", "set", "pack", "loader-version", "21.1.77"],
    );
    assert_eq!(r.code, 2);
    assert_eq!(r.json["error"], "invalid_input");
    assert_eq!(ver("pack")["loader_version"], "21.4.9");

    // Cambiar de loader también suelta la versión.
    let r = shard(data, &["instance", "set", "pack", "loader", "fabric"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(
        ver("pack"),
        json!({"mc": "1.21.4", "loader": "fabric", "loader_version": null})
    );
    let r = shard(data, &["instance", "set", "pack", "loader", "vanilla"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(ver("pack")["loader_version"], Value::Null);

    // Horizon necesita una build: no se puede poner a mano.
    let r = shard(data, &["instance", "set", "pack", "loader", "horizon"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.json["error"], "invalid_input");
    assert_eq!(ver("pack")["loader"], "vanilla");

    // Forge: el núcleo no puede comprobar su versión sin la lista (red), así que el reset de
    // la CLI es la única defensa: otra mc la suelta, la misma no.
    let crear = |nombre: &str, loader: &str, version: &str| {
        let c = shard(
            data,
            &[
                "instance",
                "create",
                nombre,
                "--mc",
                "1.21.1",
                "--loader",
                loader,
                "--loader-version",
                version,
            ],
        );
        assert_eq!(c.code, 0, "{}", c.stderr);
    };
    crear("Forja", "forge", "52.0.0");
    let r = shard(data, &["instance", "set", "forja", "mc", "1.21.1"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(ver("forja")["loader_version"], "52.0.0");
    let r = shard(data, &["instance", "set", "forja", "mc", "1.21.4"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(
        ver("forja"),
        json!({"mc": "1.21.4", "loader": "forge", "loader_version": null})
    );
    let r = shard(
        data,
        &["instance", "set", "forja", "loader-version", "54.0.0"],
    );
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let r = shard(data, &["instance", "set", "forja", "mc", "1.21.4"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(ver("forja")["loader_version"], "54.0.0");

    // Fabric y Quilt: su versión no depende de la mc, `set mc` la conserva.
    for (nombre, loader) in [("Tela", "fabric"), ("Hilo", "quilt")] {
        crear(nombre, loader, "0.16.1");
        let id = nombre.to_lowercase();
        let r = shard(data, &["instance", "set", &id, "mc", "1.21.4"]);
        assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
        assert_eq!(
            ver(&id),
            json!({"mc": "1.21.4", "loader": loader, "loader_version": "0.16.1"})
        );
    }
}

/// Los avisos de importar siguen siendo una lista de textos en `warnings` y,
/// al lado, `warning_details` trae el `kind` y los parámetros de cada uno.
#[test]
fn importar_da_los_avisos_con_su_kind_sin_tocar_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let mc = dir.path().join("mc");
    std::fs::create_dir_all(mc.join("saves/mundo")).unwrap();
    std::fs::write(mc.join("saves/mundo/level.dat"), b"x").unwrap();
    std::fs::create_dir_all(mc.join("versions/1.21.1")).unwrap();
    std::fs::write(mc.join("versions/1.21.1/1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();

    let r = shard(
        &data,
        &[
            "import",
            "dot-minecraft",
            mc.to_str().unwrap(),
            "--version",
            "1.21.1",
            "--sections",
            "saves,shaderpacks",
            "--dry-run",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let plan = &r.json["plan"];
    assert_eq!(
        plan["warnings"],
        json!(["shaderpacks does not exist; skipped"]),
        "{plan}"
    );
    assert_eq!(
        plan["warning_details"],
        json!([{
            "kind": "section_missing",
            "params": {"section": "shaderpacks"},
            "message": "shaderpacks does not exist; skipped",
        }]),
        "{plan}"
    );
}

#[test]
fn logs_muestra_el_final_y_avisa_si_no_hay() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    assert_eq!(
        shard(data, &["instance", "create", "Logs", "--mc", "1.21.1"]).code,
        0
    );

    let empty = shard(data, &["logs", "logs"]);
    assert_eq!(empty.code, 0);
    assert_eq!(empty.json["path"], Value::Null);
    assert_eq!(empty.json["warnings"].as_array().unwrap().len(), 1);

    let logs = data.join("instances/logs/game/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("latest.log"), "a\nb\nc\n").unwrap();
    let tail = shard(data, &["logs", "logs", "--tail", "2"]);
    assert_eq!(tail.code, 0);
    assert_eq!(tail.json["source"], "latest");
    assert_eq!(tail.json["lines"], json!(["b", "c"]));
    assert_eq!(tail.json["truncated"], true);

    let crash_dir = data.join("instances/logs/game/crash-reports");
    std::fs::create_dir_all(&crash_dir).unwrap();
    std::fs::write(
        crash_dir.join("crash-1.txt"),
        "---- Minecraft Crash Report ----\n",
    )
    .unwrap();
    let crash = shard(data, &["logs", "logs", "--crash"]);
    assert_eq!(crash.json["source"], "crash");
    assert_eq!(crash.json["lines"][0], "---- Minecraft Crash Report ----");
}

/// Activar o desactivar renombra y nada más: sin backup (ni en el JSON ni en
/// el texto ni en `backups/`), para mods y para packs.
#[test]
fn content_enable_y_disable_no_hacen_backup() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    assert_eq!(
        shard(data, &["instance", "create", "Mods", "--mc", "1.21.1"]).code,
        0
    );
    let game = data.join("instances/mods/game");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::create_dir_all(game.join("resourcepacks")).unwrap();
    std::fs::write(game.join("mods/a.jar"), b"jar").unwrap();
    std::fs::write(game.join("resourcepacks/p.zip"), b"zip").unwrap();

    let off = shard(data, &["content", "disable", "mods", "mod/a.jar"]);
    assert_eq!(off.code, 0, "{} {}", off.json, off.stderr);
    assert_eq!(off.json["enabled"], false);
    assert_eq!(off.json["file"], "a.jar");
    assert!(off.json.get("backup").is_none(), "{}", off.json);
    assert!(game.join("mods/a.jar.disabled").is_file());

    let on = shard(data, &["content", "enable", "mods", "mod/a.jar"]);
    assert_eq!(on.code, 0, "{}", on.stderr);
    assert_eq!(on.json["enabled"], true);
    assert!(on.json.get("backup").is_none(), "{}", on.json);
    assert_eq!(std::fs::read(game.join("mods/a.jar")).unwrap(), b"jar");

    let pack = shard(data, &["content", "disable", "mods", "resourcepack/p.zip"]);
    assert_eq!(pack.code, 0, "{}", pack.stderr);
    assert!(pack.json.get("backup").is_none(), "{}", pack.json);

    assert_eq!(
        shard(data, &["backup", "list", "mods"]).json,
        json!([]),
        "no debería haber backups"
    );
    assert!(!data.join("backups/mods").exists());
}

#[test]
fn skill_install_copia_la_skill_y_es_idempotente() {
    let dir = tempfile::tempdir().unwrap();
    let skills = dir.path().join("skills");
    let dest = skills.to_str().unwrap();

    let first = shard(dir.path(), &["skill", "install", dest]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(first.json["changed"], true);
    let text = std::fs::read_to_string(skills.join("shard/SKILL.md")).unwrap();
    assert!(text.starts_with("---\nname: shard\n"));
    assert!(text.contains("--dry-run"));

    let again = shard(dir.path(), &["skill", "install", dest]);
    assert_eq!(again.json["changed"], false);
}

#[test]
fn skill_install_guarda_la_editada_y_no_sigue_enlaces() {
    let dir = tempfile::tempdir().unwrap();
    let skills = dir.path().join("skills");
    let dest = skills.to_str().unwrap();
    let file = skills.join("shard/SKILL.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();

    // Una skill editada a mano no se pierde: queda en SKILL.md.bak.
    std::fs::write(&file, "mis notas").unwrap();
    let r = shard(dir.path(), &["skill", "install", dest]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    let backup = skills.join("shard/SKILL.md.bak");
    assert_eq!(Path::new(r.json["backup"].as_str().unwrap()), backup);
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), "mis notas");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .starts_with("---\nname: shard\n")
    );

    // Si SKILL.md es un enlace, no se escribe a través de él.
    #[cfg(unix)]
    {
        let outside = dir.path().join("mi-repo-SKILL.md");
        std::fs::write(&outside, "la de mi repo").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        let r = shard(dir.path(), &["skill", "install", dest]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "la de mi repo");
        assert!(!std::fs::symlink_metadata(&file).unwrap().is_symlink());
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .starts_with("---\nname: shard\n")
        );
    }
}

#[test]
fn horizon_sin_builds_ni_red() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    let builds = shard(data, &["horizon", "builds"]);
    assert_eq!(builds.code, 0, "{}", builds.stderr);
    assert_eq!(builds.json, json!([]));

    // Sin red no hay lista de releases.
    let install = shard(data, &["horizon", "install", "--dry-run"]);
    assert_eq!(install.code, 5);
    assert_eq!(install.json["error"], "offline");

    // Una instancia Horizon necesita una build instalada.
    seed_manifest(data);
    let create = shard(
        data,
        &[
            "instance", "create", "H", "--mc", "1.21.1", "--loader", "horizon",
        ],
    );
    assert_eq!(create.code, 2, "{}", create.stderr);
    assert_eq!(create.json["error"], "invalid_input");
    let create = shard(
        data,
        &[
            "instance",
            "create",
            "H",
            "--mc",
            "1.21.1",
            "--loader",
            "horizon",
            "--loader-version",
            "nightly-x",
        ],
    );
    assert_eq!(create.code, 3, "{}", create.stderr);
    assert_eq!(create.json["error"], "version_not_found");
}

#[test]
fn bedrock_motores_e_instancia() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    // Siempre salen los cuatro motores, con los mismos campos (docs/cli-json.md).
    let engines = shard(data, &["bedrock", "engines"]);
    assert_eq!(engines.code, 0, "{}", engines.stderr);
    let ids: Vec<&str> = engines
        .json
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "windows_store",
            "bedrock_on_linux",
            "blockintosh",
            "mcpelauncher"
        ]
    );
    let disponibles = engines
        .json
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["available"] == true)
        .count();
    assert!(disponibles <= 2);

    // La Store no deja elegir versión: la lista está vacía.
    let versions = shard(data, &["bedrock", "versions", "windows_store"]);
    assert_eq!(versions.code, 0, "{}", versions.stderr);
    assert_eq!(versions.json, json!([]));
    let bad = shard(data, &["bedrock", "versions", "flarial"]);
    assert_eq!(bad.code, 2);
    assert_eq!(bad.json["error"], "invalid_input");

    // Crear no necesita el motor instalado ni red; `--mc` no hace falta.
    let create = shard(
        data,
        &[
            "instance",
            "create",
            "Bedrock",
            "--bedrock",
            "windows_store",
        ],
    );
    assert_eq!(create.code, 0, "{}", create.stderr);
    assert_eq!(create.json["game"]["loader"], "bedrock");
    assert_eq!(create.json["game"]["mc"], "latest");
    assert_eq!(create.json["game"]["loader_version"], "windows_store");
    let build = shard(
        data,
        &[
            "instance",
            "create",
            "B2",
            "--bedrock",
            "windows_store",
            "--build",
            "1.21.130.4",
        ],
    );
    assert_eq!(build.code, 2, "{}", build.stderr);
    assert_eq!(build.json["error"], "invalid_input");
}

/// Pone `last_played` en el `instance.json` de una instancia (la CLI no tiene cómo).
fn jugada(data: &Path, id: &str, cuando: i64) {
    let file = data.join("instances").join(id).join("instance.json");
    let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    v["last_played"] = json!(cuando);
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
}

#[test]
fn edicion_en_crear_listar_y_mostrar() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);

    let java = shard(data, &["instance", "create", "Jota", "--mc", "1.21.1"]);
    assert_eq!(java.code, 0, "{}", java.stderr);
    assert_eq!(java.json["edition"], "java");
    let java = shard(
        data,
        &[
            "instance",
            "create",
            "Jota2",
            "--edition",
            "java",
            "--mc",
            "1.21.1",
        ],
    );
    assert_eq!(java.code, 0, "{}", java.stderr);

    // Sin `--engine` se usa el motor por defecto del sistema, que no depende de este test.
    let bedrock = shard(
        data,
        &["instance", "create", "Roca", "--edition", "bedrock"],
    );
    let bedrock = if bedrock.code == 0 {
        bedrock
    } else {
        // Un sistema sin motor propio (ni Windows, ni Linux, ni macOS).
        assert_eq!(bedrock.json["error"], "invalid_input");
        shard(
            data,
            &[
                "instance",
                "create",
                "Roca",
                "--edition",
                "bedrock",
                "--engine",
                "windows_store",
            ],
        )
    };
    assert_eq!(bedrock.code, 0, "{}", bedrock.stderr);
    assert_eq!(bedrock.json["edition"], "bedrock");
    assert_eq!(bedrock.json["game"]["loader"], "bedrock");

    // `--bedrock` sigue siendo `--edition bedrock --engine`.
    let alias = shard(
        data,
        &["instance", "create", "Vieja", "--bedrock", "mcpelauncher"],
    );
    assert_eq!(alias.code, 0, "{}", alias.stderr);
    assert_eq!(alias.json["game"]["loader_version"], "mcpelauncher");
    let motor = shard(
        data,
        &[
            "instance",
            "create",
            "Otra",
            "--edition",
            "bedrock",
            "--engine",
            "blockintosh",
        ],
    );
    assert_eq!(motor.json["game"]["loader_version"], "blockintosh");

    let all = shard(data, &["instance", "list"]);
    assert_eq!(all.code, 0, "{}", all.stderr);
    let edition = |l: &Value| -> Vec<String> {
        l.as_array()
            .unwrap()
            .iter()
            .map(|i| i["edition"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(all.json.as_array().unwrap().len(), 5);
    assert!(
        edition(&all.json)
            .iter()
            .all(|e| e == "java" || e == "bedrock")
    );

    let only = shard(data, &["instance", "list", "--edition", "bedrock"]);
    assert_eq!(only.json.as_array().unwrap().len(), 3);
    assert!(edition(&only.json).iter().all(|e| e == "bedrock"));
    let only = shard(data, &["instance", "list", "--edition", "java"]);
    assert_eq!(only.json.as_array().unwrap().len(), 2);
    let none = shard(data, &["instance", "list", "--edition", "horizon"]);
    assert_eq!(none.json, json!([]));
    let bad = shard(data, &["instance", "list", "--edition", "pocket"]);
    assert_eq!(bad.code, 2);
    assert_eq!(bad.json["error"], "invalid_input");

    let show = shard(data, &["instance", "show", "roca"]);
    assert_eq!(show.json["edition"], "bedrock");
    // La edición no se guarda en disco.
    let raw = std::fs::read_to_string(data.join("instances/roca/instance.json")).unwrap();
    assert!(!raw.contains("edition"), "{raw}");
}

#[test]
fn edicion_choca_con_los_flags_de_otra() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let casos: [&[&str]; 7] = [
        &["--edition", "bedrock", "--mc", "1.21.1"],
        &["--edition", "bedrock", "--loader", "fabric"],
        &["--edition", "horizon", "--mc", "1.21.1"],
        &["--edition", "horizon", "--engine", "windows_store"],
        &["--edition", "java", "--mc", "1.21.1", "--loader", "horizon"],
        &["--edition", "java", "--mc", "1.21.1", "--loader", "bedrock"],
        &[
            "--edition",
            "java",
            "--mc",
            "1.21.1",
            "--engine",
            "windows_store",
        ],
    ];
    for flags in casos {
        let mut args = vec!["instance", "create", "X"];
        args.extend_from_slice(flags);
        let r = shard(data, &args);
        assert_eq!(r.code, 2, "{flags:?}: {}", r.stderr);
        assert_eq!(r.json["error"], "invalid_input", "{flags:?}");
    }
    let sin_mc = shard(data, &["instance", "create", "X", "--edition", "java"]);
    assert_eq!(sin_mc.json["error"], "invalid_input");
    let rara = shard(data, &["instance", "create", "X", "--edition", "pocket"]);
    assert_eq!(rara.json["error"], "invalid_input");
    assert_eq!(shard(data, &["instance", "list"]).json, json!([]));
}

/// Con una build falsa en `horizon/builds` y sin red, `--edition horizon` crea la instancia.
#[cfg(unix)]
#[test]
fn crear_horizon_por_edicion() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    instalar_build_falsa(data, "v0.1.0");

    let dry = shard(
        data,
        &[
            "instance",
            "create",
            "Cielo",
            "--edition",
            "horizon",
            "--build",
            "v0.1.0",
            "--dry-run",
        ],
    );
    assert_eq!(dry.code, 0, "{}", dry.stderr);
    assert_eq!(dry.json["dry_run"], true);
    assert_eq!(dry.json["instance"], Value::Null);
    assert_eq!(shard(data, &["instance", "list"]).json, json!([]));

    let r = shard(
        data,
        &[
            "instance",
            "create",
            "Cielo",
            "--edition",
            "horizon",
            "--build",
            "v0.1.0",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json["instance"]["edition"], "horizon");
    assert_eq!(r.json["instance"]["game"]["loader_version"], "v0.1.0");
    assert_eq!(r.json["build"]["tag"], "v0.1.0");

    let list = shard(data, &["instance", "list", "--edition", "horizon"]);
    assert_eq!(list.json.as_array().unwrap().len(), 1);
    assert_eq!(list.json[0]["edition"], "horizon");
}

/// Una build como la que deja `horizon install`, sin pasar por la red ni la firma.
#[cfg(unix)]
fn instalar_build_falsa(data: &Path, tag: &str) {
    use std::os::unix::fs::PermissionsExt;
    let builds = data.join("horizon/builds");
    let dir = builds.join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("horizon-client");
    std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let meta = json!({
        "tag": tag, "source": "import", "sha256": null, "installed_at": 1,
        "info": {
            "launch_api": "0.1.1", "horizon": tag, "minecraft": "26.3", "java_major": 25,
            "client_options": [], "prepare_options": [],
        },
    });
    std::fs::write(builds.join(format!("{tag}.json")), meta.to_string()).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn lanzar_por_edicion() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    // Sin ninguna de la edición: not_found con la orden para crearla.
    let vacio = shard(data, &["launch", "--edition", "horizon"]);
    assert_eq!(vacio.code, 3, "{}", vacio.stderr);
    assert_eq!(vacio.json["error"], "instance_not_found");
    assert_eq!(
        vacio.json["message"],
        "No horizon instances. Create one with `shard instance create <name> --edition horizon`."
    );
    // Sin instancia ni edición, clap pide la instancia.
    let nada = shard(data, &["launch"]);
    assert_eq!(nada.code, 2);

    // Dos Bedrock: gana la jugada más recientemente; si ninguna se jugó, la más nueva.
    for n in ["Vieja", "Nueva"] {
        let r = shard(
            data,
            &[
                "instance",
                "create",
                n,
                "--edition",
                "bedrock",
                "--engine",
                "bedrock_on_linux",
            ],
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
    }
    jugada(data, "vieja", 100);
    jugada(data, "nueva", 50);
    assert_eq!(elegida(data, &["--edition", "bedrock"]), "vieja");
    jugada(data, "nueva", 200);
    assert_eq!(elegida(data, &["--edition", "bedrock"]), "nueva");

    // Con instancia y otra edición: choque.
    let choque = shard(data, &["launch", "vieja", "--edition", "java", "--print"]);
    assert_eq!(choque.code, 2, "{}", choque.stderr);
    assert_eq!(choque.json["error"], "invalid_input");
    // La instancia nombrada con su misma edición se abre sin más.
    let igual = shard_con_motor(
        data,
        &["launch", "vieja", "--edition", "bedrock", "--print"],
    );
    assert_eq!(igual.code, 0, "{}", igual.stderr);
}

/// `launch --print` con un `bedrock-on-linux` falso en el PATH: la carpeta (`cwd`) de la
/// instancia que abriría.
fn elegida(data: &Path, flags: &[&str]) -> String {
    let mut args = vec!["launch"];
    args.extend_from_slice(flags);
    args.push("--print");
    let r = shard_con_motor(data, &args);
    assert_eq!(r.code, 0, "{}", r.stderr);
    Path::new(r.json["cwd"].as_str().expect("cwd"))
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// Como `shard`, con un `bedrock-on-linux` en el PATH para que el motor esté "instalado".
fn shard_con_motor(data: &Path, args: &[&str]) -> Run {
    let bin = data.join("bin-falso");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("bedrock-on-linux");
    std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    run(data, args, Some(&bin))
}
// --- Propiedades ---------------------------------------------------------------------------

const SKILL_MD: &str = include_str!("../../skills/shard/SKILL.md");

/// Cómo está `<dest>/shard/SKILL.md` antes de instalar.
#[derive(Debug, Clone)]
enum Previa {
    Nada,
    Igual,
    /// Un archivo con otro contenido (editado a mano, CRLF, binario…).
    Editada(Vec<u8>),
    /// Un enlace a un archivo de fuera con otro contenido (solo Unix).
    Enlace(Vec<u8>),
    /// Un enlace que no lleva a ningún sitio (solo Unix).
    EnlaceRoto,
}

fn distinto_de_la_skill(b: &[u8]) -> bool {
    b != SKILL_MD.as_bytes()
}

fn previas() -> BoxedStrategy<Previa> {
    let contenido = prop_oneof![
        prop::collection::vec(any::<u8>(), 0..64),
        "\\PC{0,40}".prop_map(String::into_bytes),
        Just(format!("{SKILL_MD}\n# mi nota\n").into_bytes()),
        Just(SKILL_MD.replace('\n', "\r\n").into_bytes()),
    ]
    .prop_filter("igual a la skill", |b| distinto_de_la_skill(b));
    let base = prop_oneof![
        Just(Previa::Nada),
        Just(Previa::Igual),
        contenido.clone().prop_map(Previa::Editada),
    ]
    .boxed();
    #[cfg(unix)]
    let base = prop_oneof![
        base,
        contenido.prop_map(Previa::Enlace),
        Just(Previa::EnlaceRoto),
    ]
    .boxed();
    base
}

proptest! {
    #![proptest_config(config(16))]

    /// Sea cual sea la SKILL.md que había (nada, la misma, editada, un enlace
    /// vivo o roto, con o sin un .bak viejo): queda la skill como archivo
    /// normal, lo anterior se guarda sin tocar el destino de un enlace, y una
    /// segunda instalación no cambia nada.
    #[test]
    fn skill_install_conserva_lo_anterior_y_es_idempotente(
        previa in previas(),
        bak_viejo in prop::option::of(prop::collection::vec(any::<u8>(), 0..16)),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let skills = dir.path().join("skills");
        let dest = skills.to_str().unwrap();
        let carpeta = skills.join("shard");
        let file = carpeta.join("SKILL.md");
        let bak = carpeta.join("SKILL.md.bak");
        let fuera = dir.path().join("fuera-SKILL.md");
        std::fs::create_dir_all(&carpeta).unwrap();
        match &previa {
            Previa::Nada => {}
            Previa::Igual => std::fs::write(&file, SKILL_MD).unwrap(),
            Previa::Editada(b) => std::fs::write(&file, b).unwrap(),
            #[cfg(unix)]
            Previa::Enlace(b) => {
                std::fs::write(&fuera, b).unwrap();
                std::os::unix::fs::symlink(&fuera, &file).unwrap();
            }
            #[cfg(unix)]
            Previa::EnlaceRoto => {
                std::os::unix::fs::symlink(dir.path().join("no-existe"), &file).unwrap();
            }
            #[cfg(not(unix))]
            Previa::Enlace(_) | Previa::EnlaceRoto => unreachable!(),
        }
        if let Some(b) = &bak_viejo {
            std::fs::write(&bak, b).unwrap();
        }
        let hay_algo = !matches!(previa, Previa::Nada);
        let cambia = !matches!(previa, Previa::Igual);

        let r = shard(dir.path(), &["skill", "install", dest]);
        prop_assert_eq!(r.code, 0, "{}", r.stderr);
        prop_assert_eq!(&r.json["changed"], &json!(cambia));
        // Siempre queda la skill, como archivo normal (no un enlace).
        prop_assert_eq!(std::fs::read(&file).unwrap(), SKILL_MD.as_bytes());
        prop_assert!(!std::fs::symlink_metadata(&file).unwrap().is_symlink());

        if cambia && hay_algo {
            // Lo anterior se aparta entero y el JSON dice dónde.
            let Some(dijo) = r.json["backup"].as_str() else {
                return Err(TestCaseError::fail(format!("sin backup de lo anterior: {}", r.json)));
            };
            prop_assert_eq!(Path::new(dijo), bak.as_path());
            match &previa {
                Previa::Editada(b) => prop_assert_eq!(&std::fs::read(&bak).unwrap(), b),
                Previa::Enlace(b) => {
                    // Es el mismo enlace y el archivo de fuera sigue como estaba.
                    prop_assert!(std::fs::symlink_metadata(&bak).unwrap().is_symlink());
                    prop_assert_eq!(&std::fs::read(&bak).unwrap(), b);
                    prop_assert_eq!(&std::fs::read(&fuera).unwrap(), b);
                }
                Previa::EnlaceRoto => {
                    prop_assert!(std::fs::symlink_metadata(&bak).unwrap().is_symlink());
                }
                _ => unreachable!(),
            }
        } else {
            prop_assert_eq!(&r.json["backup"], &Value::Null);
            // Sin nada que apartar, el .bak de antes se queda como estaba.
            prop_assert_eq!(std::fs::read(&bak).ok(), bak_viejo.clone());
        }

        // Segunda vez: nada que cambiar, ni copia nueva.
        let bak_tras_1 = std::fs::read(&bak).ok();
        let otra = shard(dir.path(), &["skill", "install", dest]);
        prop_assert_eq!(otra.code, 0, "{}", otra.stderr);
        prop_assert_eq!(&otra.json["changed"], &json!(false));
        prop_assert_eq!(&otra.json["backup"], &Value::Null);
        prop_assert_eq!(std::fs::read(&bak).ok(), bak_tras_1);
        prop_assert_eq!(std::fs::read(&file).unwrap(), SKILL_MD.as_bytes());
    }
}

/// Versión de Minecraft numérica: `1.m` o `1.m.p`.
fn mc_num(t: (u32, u32, u32)) -> String {
    if t.2 == 0 {
        format!("{}.{}", t.0, t.1)
    } else {
        format!("{}.{}.{}", t.0, t.1, t.2)
    }
}

/// Deja en la caché el manifiesto con estas versiones (la última es `latest`).
fn seed_manifest_con(data: &Path, ids: &[String], latest: &str) {
    let url = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
    let versions: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id": id, "type": "release", "url": format!("https://example.invalid/{id}.json")}))
        .collect();
    let body = json!({"latest": {"release": latest, "snapshot": latest}, "versions": versions});
    let entry = json!({
        "url": url, "etag": null, "last_modified": null,
        "fetched_at": 0, "body": body.to_string(),
    });
    let hash = hex::encode(Sha256::digest(url.as_bytes()));
    let dir = data.join("cache").join("http");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{}.json", &hash[..32])), entry.to_string()).unwrap();
}

/// Lo que se pide con `--mc`: una versión numérica (de las del manifiesto o no)
/// una prerrelease o candidata (`1.21-pre1`, `1.21.2-rc1`: ids reales de Mojang,
/// que van antes que su versión) o algo que no es un número de versión (un
/// snapshot, una palabra).
#[derive(Debug, Clone)]
enum Pedida {
    Numerica((u32, u32, u32)),
    /// Versión base, `pre` o `rc` y su número.
    Pre((u32, u32, u32), &'static str, u32),
    Otra(String),
}

proptest! {
    #![proptest_config(config(32))]

    /// Sin red, con el manifiesto de la caché: una versión que está sale sin
    /// aviso; una que no está y es posterior a la última conocida se crea con
    /// aviso (puede haber salido después de guardar la caché); cualquier otra
    /// (anterior, snapshot, texto) no existe. Una prerrelease va antes que su
    /// versión: `1.21-pre1` solo es posterior a la última si `1.21` lo es.
    #[test]
    fn instance_create_sin_red_segun_el_manifiesto_guardado(
        en_manifiesto in prop::collection::btree_set((Just(1u32), 0u32..30, 0u32..6), 1..6),
        pedida in prop_oneof![
            (Just(1u32), 0u32..40, 0u32..8).prop_map(Pedida::Numerica),
            (0u32..4, 0u32..40, 0u32..8).prop_map(Pedida::Numerica),
            ((Just(1u32), 0u32..40, 0u32..8), prop::sample::select(&["pre", "rc"][..]), 1u32..10)
                .prop_map(|(t, tipo, n)| Pedida::Pre(t, tipo, n)),
            "[0-9]{2}w[0-9]{2}[a-e]".prop_map(Pedida::Otra),
            "[a-z]{3,8}".prop_map(Pedida::Otra),
        ],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let ids: Vec<String> = en_manifiesto.iter().copied().map(mc_num).collect();
        let ultima = *en_manifiesto.iter().max().unwrap();
        seed_manifest_con(data, &ids, &mc_num(ultima));
        let (mc, esperado) = match &pedida {
            Pedida::Numerica(t) => {
                let mc = mc_num(*t);
                let esperado = if ids.contains(&mc) {
                    "esta"
                } else if *t > ultima {
                    "posterior"
                } else {
                    "no existe"
                };
                (mc, esperado)
            }
            Pedida::Pre(t, tipo, n) => {
                let mc = format!("{}-{tipo}{n}", mc_num(*t));
                (mc, if *t > ultima { "posterior" } else { "no existe" })
            }
            Pedida::Otra(s) => (s.clone(), if ids.contains(s) { "esta" } else { "no existe" }),
        };

        let r = shard(data, &["instance", "create", "Prueba", "--mc", &mc]);
        match esperado {
            "esta" => {
                prop_assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
                prop_assert!(r.json.get("warnings").is_none(), "{}", r.json);
            }
            "posterior" => {
                prop_assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
                let w = r.json["warnings"].as_array().expect("warnings");
                prop_assert!(w[0].as_str().unwrap().contains(&mc), "{w:?}");
            }
            _ => {
                prop_assert_eq!(r.code, 3, "{} {}", r.json, r.stderr);
                prop_assert_eq!(&r.json["error"], &json!("version_not_found"));
                prop_assert_eq!(&shard(data, &["instance", "list"]).json, &json!([]));
            }
        }
    }
}

/// `instance.json` hecho a mano en `instances/<carpeta>`; `false` si la carpeta ya existe
/// (en un disco que no distingue mayúsculas, otra variante del nombre).
fn instancia_a_mano(data: &Path, carpeta: &str) -> bool {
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

/// Crear una instancia cuyo id solo cambia en mayúsculas de otra es un error propio (código
/// 7, con `existing`); si ya hay dos así en disco, `instance list` las da y avisa.
#[test]
fn ids_que_solo_cambian_en_mayusculas() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    assert!(instancia_a_mano(data, "Mundo"));
    let r = shard(data, &["instance", "create", "mundo", "--mc", "1.21.1"]);
    assert_eq!(r.code, 7, "{}", r.stderr);
    assert_eq!(r.json["error"], "instance_id_case_conflict");
    assert_eq!(r.json["existing"], "Mundo");
    assert!(!data.join("instances/mundo-2").exists());

    // Sin aviso mientras no hay dos.
    let l = shard(data, &["instance", "list"]);
    assert_eq!(l.code, 0, "{}", l.stderr);
    assert!(!l.stderr.contains("warnings"), "{}", l.stderr);
    if !instancia_a_mano(data, "mundo") {
        return; // Disco que no distingue mayúsculas: no caben las dos.
    }
    let l = shard(data, &["instance", "list"]);
    assert_eq!(l.code, 0, "{}", l.stderr);
    assert_eq!(l.json.as_array().unwrap().len(), 2);
    let linea = l
        .stderr
        .lines()
        .find(|x| x.contains("warnings"))
        .expect("aviso");
    let avisos: Value = serde_json::from_str(linea).unwrap();
    let aviso = avisos["warnings"][0].as_str().unwrap();
    assert!(aviso.contains("Mundo, mundo"), "{aviso}");

    // Con el log por defecto (sin RUST_LOG) el aviso sale una vez: en `--json` stderr es solo
    // la línea `{"warnings": …}`, y en texto solo la línea `aviso: …`. Buscar por nombre
    // (`find_instance` relee la lista) no avisa.
    let stderr = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(data)
            .arg("--offline")
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env_remove("RUST_LOG")
            .output()
            .expect("arranca shard");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        err.lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let json = stderr(&["--json", "instance", "list"]);
    assert_eq!(json.len(), 1, "{json:?}");
    let avisos: Value = serde_json::from_str(&json[0]).expect("stderr es JSON");
    assert_eq!(avisos["warnings"].as_array().unwrap().len(), 1, "{json:?}");
    let texto = stderr(&["instance", "list"]);
    assert_eq!(texto.len(), 1, "{texto:?}");
    assert!(
        texto[0].starts_with("warning: ") && texto[0].contains("Mundo, mundo"),
        "{texto:?}"
    );
    let buscar = stderr(&["--json", "instance", "show", "Mund"]);
    assert_eq!(buscar, Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn motores_unificados_y_filtro_por_edicion() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    // Sin builds: Horizon aparece, sin motor detectado y con la lista de builds vacía.
    let todos = shard(data, &["engines", "status"]);
    assert_eq!(todos.code, 0, "{}", todos.stderr);
    let lista = todos.json.as_array().unwrap();
    let horizon = lista.iter().find(|e| e["id"] == "horizon").unwrap();
    assert_eq!(horizon["edition"], "horizon");
    assert_eq!(horizon["name"], "Horizon");
    assert_eq!(horizon["available"], true);
    assert_eq!(horizon["detected"], Value::Null);
    assert_eq!(horizon["install"]["kind"], "verified");
    assert_eq!(horizon["chooses_version"], true);
    assert_eq!(horizon["launch"], "process");
    assert_eq!(horizon["builds"], json!([]));
    // Los de Bedrock traen los mismos campos que `bedrock engines`, más la edición.
    let bedrock = shard(data, &["bedrock", "engines"]);
    let ids = |v: &Value, e: &str| -> Vec<Value> {
        v.as_array()
            .unwrap()
            .iter()
            .filter(|m| e.is_empty() || m["edition"] == e)
            .map(|m| m["id"].clone())
            .collect()
    };
    assert_eq!(ids(&todos.json, "bedrock"), ids(&bedrock.json, ""));
    assert!(lista.iter().all(|e| e["edition"] != "java"));

    // Con una build instalada, Horizon la detecta.
    instalar_build_falsa(data, "v0.2.0");
    let solo = shard(data, &["engines", "status", "--edition", "horizon"]);
    assert_eq!(solo.code, 0, "{}", solo.stderr);
    let lista = solo.json.as_array().unwrap();
    assert_eq!(lista.len(), 1);
    assert_eq!(lista[0]["detected"]["version"], "v0.2.0");
    assert_eq!(lista[0]["builds"], json!(["v0.2.0"]));
    assert!(
        lista[0]["detected"]["path"]
            .as_str()
            .unwrap()
            .ends_with("v0.2.0")
    );

    let solo = shard(data, &["engines", "status", "--edition", "bedrock"]);
    assert!(ids(&solo.json, "horizon").is_empty());
    assert_eq!(
        shard(data, &["engines", "status", "--edition", "java"]).code,
        2
    );
}

#[test]
fn instalar_motor_desconocido_o_que_no_se_instala() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    for motor in ["nadie", "windows_store", "mcpelauncher"] {
        let r = shard(data, &["engines", "install", motor]);
        assert_eq!(r.code, 2, "{motor}: {}", r.stderr);
        assert_eq!(r.json["error"], "invalid_input", "{motor}");
    }
    // Horizon sin red: el mismo error que `horizon install`.
    let r = shard(data, &["engines", "install", "horizon", "--dry-run"]);
    assert_eq!(r.code, 5, "{}", r.stderr);
    assert_eq!(r.json["error"], "offline");
}

/// `instance duplicate` crea otra instancia con su propio id (sin pisar la original) e
/// `instance stop` sin partida en marcha no hace nada y lo avisa.
#[test]
fn instance_duplicate_y_stop() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    assert_eq!(
        shard(data, &["instance", "create", "Base", "--mc", "1.21.1"]).code,
        0
    );
    std::fs::write(data.join("instances/base/game/options.txt"), "fov:90\n").unwrap();

    let copia = shard(data, &["instance", "duplicate", "base"]);
    assert_eq!(copia.code, 0, "{}", copia.stderr);
    assert_eq!(copia.json["id"], "base-copia");
    assert_eq!(copia.json["name"], "Base (copia)");
    assert_eq!(
        std::fs::read_to_string(data.join("instances/base-copia/game/options.txt")).unwrap(),
        "fov:90\n"
    );
    let otra = shard(data, &["instance", "duplicate", "base", "--name", "Base"]);
    assert_eq!(otra.code, 0, "{}", otra.stderr);
    assert_eq!(otra.json["id"], "base-2");

    let stop = shard(data, &["instance", "stop", "base"]);
    assert_eq!(stop.code, 0, "{}", stop.stderr);
    assert_eq!(
        stop.json,
        json!({"instance_id": "base", "stopped": false, "pid": null,
               "warnings": ["base is not running: nothing to stop"]})
    );
}

/// `shard lan` with `--json`, offline: status and off read the disk, link has nothing with
/// the game closed, and setup needs Modrinth to pick the e4mc build.
#[test]
fn lan_status_link_off_and_setup_offline() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(
        data,
        &[
            "instance", "create", "Humo", "--mc", "1.21.1", "--loader", "fabric",
        ],
    );
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);

    let off = json!({
        "instance_id": "humo", "installed": false, "enabled": false,
        "file": null, "version": null,
    });
    let status = shard(data, &["lan", "status", "humo"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    assert_eq!(status.json, off);
    let link = shard(data, &["lan", "link", "humo", "--wait", "5"]);
    assert_eq!(link.code, 0, "{}", link.stderr);
    assert_eq!(
        link.json,
        json!({"instance_id": "humo", "running": false, "domain": null})
    );
    let disabled = shard(data, &["lan", "off", "humo"]);
    assert_eq!(disabled.code, 0, "{}", disabled.stderr);
    assert_eq!(disabled.json, off);

    let setup = shard(data, &["lan", "setup", "humo", "--dry-run"]);
    assert_ne!(setup.code, 0);
    assert_eq!(setup.json["error"], "offline", "{}", setup.json);
}

/// A jar with only a `fabric.mod.json`.
fn fabric_jar(id: &str, environment: &str) -> Vec<u8> {
    use std::io::Write;
    let meta = json!({"schemaVersion": 1, "id": id, "version": "1", "environment": environment});
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(meta.to_string().as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

/// `shard host` offline: a server made from a Fabric instance gets its server mods
/// and does not start, nor take the EULA, without the person.
#[test]
fn host_makes_a_server_that_waits_for_the_eula() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(
        data,
        &[
            "instance", "create", "Humo", "--mc", "1.21.1", "--loader", "fabric",
        ],
    );
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let mods = data.join("instances/humo/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("sodium.jar"), fabric_jar("sodium", "client")).unwrap();
    std::fs::write(mods.join("lithium.jar"), fabric_jar("lithium", "*")).unwrap();

    let plan = shard(data, &["host", "create", "humo", "--dry-run"]);
    assert_eq!(plan.code, 0, "{}", plan.stderr);
    assert_eq!(plan.json["dry_run"], true);
    assert_eq!(plan.json["kind"], "fabric");
    assert_eq!(shard(data, &["host", "list"]).json, json!([]));

    let r = shard(data, &["host", "create", "humo", "--name", "Con amigos"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(r.json["server"]["id"], "con-amigos");
    assert_eq!(r.json["mods"]["copied"], json!(["lithium.jar"]));
    assert_eq!(
        r.json["mods"]["left_out"],
        json!([{"file": "sodium.jar", "reason": "client_only"}])
    );
    let list = shard(data, &["host", "list"]).json;
    assert_eq!(list[0]["state"], "stopped", "{list}");
    assert_eq!(list[0]["eula"], Value::Null, "{list}");

    // Without a terminal, the EULA cannot be accepted, and without it nothing starts.
    for args in [
        ["host", "eula", "con-amigos"],
        ["host", "start", "con-amigos"],
    ] {
        let r = shard(data, &args);
        assert_eq!(r.code, 7, "{args:?}: {} {}", r.json, r.stderr);
        assert_eq!(r.json["error"], "consent_required", "{args:?}");
    }
    let r = shard(data, &["host", "invite", "con-amigos", "Ana"]);
    assert_eq!(r.json["error"], "server_not_running", "{}", r.json);
    let r = shard(data, &["host", "logs", "con-amigos"]);
    assert_eq!(r.json["path"], Value::Null, "{}", r.json);
    let r = shard(data, &["host", "remove", "con-amigos"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(shard(data, &["host", "list"]).json, json!([]));
}
