//! The CLI seen from outside, as an agent uses it: `--json`, exit codes and warnings.
//! All with `--offline` and a temporary data directory.

mod comun;

use std::path::Path;
use std::process::Command;

use comun::write;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Each case launches processes: fixed seed (deterministic CI) and few cases.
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

/// `bin` is prepended to the PATH (fake programs).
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

/// What the command prints for a person, without `--json`. It has to end well.
fn plain(data: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .arg("--offline")
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .envs(env.iter().copied())
        .output()
        .expect("shard starts");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {stderr}");
    String::from_utf8(out.stdout).unwrap()
}

/// Leaves in the HTTP cache a version manifest with only 1.21.1.
fn seed_manifest(data: &Path) {
    let body = json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [{"id": "1.21.1", "type": "release", "url": "https://example.invalid/1.21.1.json"}],
    });
    seed_http(
        data,
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        &body,
    );
}

/// Leaves `body` in the HTTP cache as the answer of `url`.
fn seed_http(data: &Path, url: &str, body: &Value) {
    let entry = json!({
        "url": url, "etag": null, "last_modified": null,
        "fetched_at": 0, "body": body.to_string(),
    });
    let hash = hex::encode(Sha256::digest(url.as_bytes()));
    let dir = data.join("cache").join("http");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{}.json", &hash[..32])), entry.to_string()).unwrap();
}

/// If one Roxy instance does not come in, the error also says which ones did and what was left out of
/// them: the next import skips those.
#[test]
fn una_importacion_a_medias_dice_lo_que_entro() {
    let dir = tempfile::tempdir().unwrap();
    let (data, roxy) = (dir.path().join("data"), dir.path().join("roxy"));
    for id in ["dos-1700000002", "uno-1700000001"] {
        let from = roxy.join("game/accounts/acc/instances").join(id);
        write(
            from.join("instance.json"),
            json!({"id": id, "name": id, "mcVersion": "1.21.1", "loaderType": "vanilla"})
                .to_string(),
        );
        write(from.join(".modrinth_sources.json"), "not json");
    }
    // The id of the first one is taken by a folder that differs only in case.
    std::fs::create_dir_all(data.join("instances/DOS")).unwrap();
    let r = shard(
        &data,
        &["import", "roxy", "--source", roxy.to_str().unwrap()],
    );
    assert_eq!(r.code, 7, "{}", r.json);
    assert_eq!(r.json["error"], "instance_id_case_conflict");
    let warnings = r.json["warnings"].to_string();
    for said in [
        "dos-1700000002: could not be imported",
        "uno: invalid .modrinth_sources.json",
        "imported: uno",
    ] {
        assert!(warnings.contains(said), "{said}: {warnings}");
    }
    assert!(data.join("instances/uno/instance.json").is_file());
}

/// `instance list` skips an instance whose `instance.json` cannot be read, and says so in
/// `warnings` (`docs/cli-json.md`, "Warnings").
#[test]
fn the_list_warns_about_a_damaged_instance() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    assert!(instancia_a_mano(data, "buena"));
    write(data.join("instances/rota/instance.json"), r#"{"id": "ro"#);
    // A loose file is no instance: nothing to warn about.
    write(data.join("instances/.DS_Store"), "x");
    let l = shard(data, &["instance", "list"]);
    assert_eq!(l.code, 0, "{}", l.stderr);
    assert_eq!(l.json.as_array().unwrap().len(), 1);
    let v: Value = serde_json::from_str(l.stderr.trim()).unwrap_or_default();
    let warnings = v["warnings"].as_array().cloned().unwrap_or_default();
    assert_eq!(warnings.len(), 1, "{:?}", l.stderr);
    assert!(warnings[0].as_str().unwrap().contains("rota"), "{v}");
}

#[test]
fn nombres_repetidos_dan_ambigua_y_codigos_por_clase() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    // Without a manifest (offline and no cache): it is created, with the warning inside the JSON.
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
    // The exact id still works.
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

    // Wrong use of the arguments: clap also exits with 2.
    let usage = shard(data, &["content", "updates", "mismo-2", "--dry-run"]);
    assert_eq!(usage.code, 2);

    // No network and no Modrinth cache: the network class (exit code 5).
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

    // Earlier than the latest in the manifest and not in it: it does not exist.
    let bad = shard(data, &["instance", "create", "Rara", "--mc", "1.20.9"]);
    assert_eq!(bad.code, 3);
    assert_eq!(bad.json["error"], "version_not_found");
    assert_eq!(shard(data, &["instance", "list"]).json, json!([]));

    // Later than the latest the cache knows: without network it may already exist, so it is
    // created with a warning.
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

/// `instance set mc` rejects a version that does not exist, as `instance create` does, and changes
/// nothing.
#[test]
fn instance_set_mc_checks_that_the_version_exists() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let c = shard(
        data,
        &[
            "instance",
            "create",
            "Pack",
            "--mc",
            "1.21.1",
            "--loader",
            "fabric",
            "--loader-version",
            "0.16.1",
        ],
    );
    assert_eq!(c.code, 0, "{}", c.stderr);

    let bad = shard(data, &["instance", "set", "pack", "mc", "1.20.9"]);
    assert_eq!(bad.code, 3, "{} {}", bad.json, bad.stderr);
    assert_eq!(bad.json["error"], "version_not_found");
    assert_eq!(
        shard(data, &["instance", "show", "pack"]).json["game"],
        json!({"mc": "1.21.1", "loader": "fabric", "loader_version": "0.16.1"})
    );
    // The spaces around it do not count, neither for its own version nor for another one.
    for (typed, mc) in [(" 1.21.1 ", "1.21.1"), (" 1.21.4 ", "1.21.4")] {
        let r = shard(data, &["instance", "set", "pack", "mc", typed]);
        assert_eq!(r.code, 0, "{typed:?}: {} {}", r.json, r.stderr);
        assert_eq!(r.json["game"]["mc"], mc, "{typed:?}");
    }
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

    // Another mc with the version of the previous one is not valid: the CLI drops it (the most
    // recent one).
    let r = shard(data, &["instance", "set", "pack", "mc", "1.21.4"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(
        ver("pack"),
        json!({"mc": "1.21.4", "loader": "neoforge", "loader_version": null})
    );

    // Pinning a version of that mc is saved; one from another is not, and nothing changes.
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

    // Changing the loader also drops the version.
    let r = shard(data, &["instance", "set", "pack", "loader", "fabric"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(
        ver("pack"),
        json!({"mc": "1.21.4", "loader": "fabric", "loader_version": null})
    );
    let r = shard(data, &["instance", "set", "pack", "loader", "vanilla"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(ver("pack")["loader_version"], Value::Null);

    // Horizon needs a build: it cannot be set by hand.
    let r = shard(data, &["instance", "set", "pack", "loader", "horizon"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.json["error"], "invalid_input");
    assert_eq!(ver("pack")["loader"], "vanilla");

    // Forge: the core cannot check its version without the list (network), so the CLI's reset
    // is the only defense: another mc drops it, the same one does not.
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

    // Fabric and Quilt: another mc drops the version too, as the app's version change does
    // (the version is usually the one the first launch pinned, and an old loader may not run
    // a newer Minecraft); the same mc keeps it.
    for (nombre, loader) in [("Tela", "fabric"), ("Hilo", "quilt")] {
        crear(nombre, loader, "0.16.1");
        let id = nombre.to_lowercase();
        let r = shard(data, &["instance", "set", &id, "mc", "1.21.1"]);
        assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
        assert_eq!(ver(&id)["loader_version"], "0.16.1");
        let r = shard(data, &["instance", "set", &id, "mc", "1.21.4"]);
        assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
        assert_eq!(
            ver(&id),
            json!({"mc": "1.21.4", "loader": loader, "loader_version": null})
        );
    }
}

/// In text, `version list` and `loader versions` print everything they have, also the oldest.
#[test]
fn the_version_lists_reach_the_oldest_one() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let mut versions: Vec<Value> = (0..60)
        .map(|n| json!({"id": format!("1.{}", 99 - n), "type": "release", "url": "https://example.invalid/v.json"}))
        .collect();
    versions
        .push(json!({"id": "b1.7.3", "type": "old_beta", "url": "https://example.invalid/v.json"}));
    seed_http(
        data,
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        &json!({"latest": {"release": "1.99", "snapshot": "1.99"}, "versions": versions}),
    );
    let builds: Vec<Value> = (0..60)
        .map(|n| json!({"loader": {"version": format!("0.{}.0", 99 - n)}}))
        .collect();
    seed_http(
        data,
        "https://meta.fabricmc.net/v2/versions/loader/1.99",
        &json!(builds),
    );
    for (args, oldest) in [
        (&["version", "list"][..], "1.40"),
        (&["version", "list", "--all"], "b1.7.3"),
        (&["loader", "versions", "fabric", "1.99"], "0.40.0"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(data)
            .arg("--offline")
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let last = text.lines().last().unwrap_or_default();
        assert_eq!(last.split(' ').next(), Some(oldest), "{args:?}: {text}");
    }
}

/// A Bedrock instance takes no Java loader: it has no Minecraft Java version, and it would lose its
/// engine. Nothing is saved.
#[test]
fn a_bedrock_instance_takes_no_java_loader() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let create = ["instance", "create", "Roca", "--bedrock", "windows_store"];
    let r = shard(data, &create);
    assert_eq!(r.code, 0, "{}", r.stderr);
    for loader in ["fabric", "vanilla"] {
        let r = shard(data, &["instance", "set", "roca", "loader", loader]);
        assert_eq!(r.code, 2, "{loader}: {}", r.json);
        assert_eq!(r.json["error"], "invalid_input");
        assert_eq!(
            shard(data, &["instance", "show", "roca"]).json["game"],
            json!({"mc": "latest", "loader": "bedrock", "loader_version": "windows_store"})
        );
    }
}

/// Instances and servers are found by their name in any case, also with letters outside English.
#[test]
fn a_name_is_found_in_any_case_in_any_alphabet() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    for (name, query) in [("ÉPICO", "épico"), ("Выживание", "выживание")] {
        let r = shard(data, &["instance", "create", name, "--mc", "1.21.1"]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        let r = shard(data, &["instance", "show", query]);
        assert_eq!(r.code, 0, "{query}: {}", r.json);
        assert_eq!(r.json["name"], name);

        let add = ["servers", "add", "play.example.org", "--name", name];
        let r = shard(data, &add);
        assert_eq!(r.code, 0, "{}", r.stderr);
        let r = shard(data, &["servers", "remove", query]);
        assert_eq!(r.code, 0, "{query}: {}", r.json);
    }
}

/// The import warnings are still a list of texts in `warnings` and, next to it,
/// `warning_details` carries the `kind` and the parameters of each one.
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

/// Enabling or disabling renames and nothing else: no backup (not in the JSON, not in the
/// text, not in `backups/`), for mods and for packs.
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

    // A hand-edited skill is not lost: it stays in SKILL.md.bak.
    write(&file, "mis notas");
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

    // If SKILL.md is a link, nothing is written through it.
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

    // Without network there is no list of releases.
    let install = shard(data, &["horizon", "install", "--dry-run"]);
    assert_eq!(install.code, 5);
    assert_eq!(install.json["error"], "offline");

    // A Horizon instance needs an installed build.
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

    // The four engines always come out, with the same fields (docs/cli-json.md).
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

    // The Store does not let you choose a version: the list is empty.
    let versions = shard(data, &["bedrock", "versions", "windows_store"]);
    assert_eq!(versions.code, 0, "{}", versions.stderr);
    assert_eq!(versions.json, json!([]));
    let bad = shard(data, &["bedrock", "versions", "flarial"]);
    assert_eq!(bad.code, 2);
    assert_eq!(bad.json["error"], "invalid_input");

    // Creating needs neither the engine installed nor network; `--mc` is not needed.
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

/// Sets `last_played` in the `instance.json` of an instance (the CLI has no way to).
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

    // Without `--engine` the system's default engine is used, which does not depend on this
    // test.
    let bedrock = shard(
        data,
        &["instance", "create", "Roca", "--edition", "bedrock"],
    );
    let bedrock = if bedrock.code == 0 {
        bedrock
    } else {
        // A system with no engine of its own (neither Windows, nor Linux, nor macOS).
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
    // The edition is not saved on disk.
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

/// With a fake build in `horizon/builds` and no network, `--edition horizon` creates the
/// instance.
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

/// A build like the one `horizon install` leaves, without going through the network or the
/// signature.
#[cfg(unix)]
fn instalar_build_falsa(data: &Path, tag: &str) {
    use std::os::unix::fs::PermissionsExt;
    let builds = data.join("horizon/builds");
    let dir = builds.join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    for program in ["horizon-client", "horizon-prepare"] {
        let exe = dir.join(program);
        std::fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let meta = json!({
        "tag": tag, "source": "import", "sha256": null, "installed_at": 1,
        "info": {
            "launch_api": "0.1.1", "horizon": tag, "minecraft": "26.3", "java_major": 25,
            "client_options": [], "prepare_options": [],
        },
    });
    std::fs::write(builds.join(format!("{tag}.json")), meta.to_string()).unwrap();
}

/// `launch --edition` with none of that edition names a command to create one: that command, with
/// its placeholders filled in, has every option `instance create` asks for.
#[test]
fn the_command_to_create_the_first_instance_of_an_edition_is_complete() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    for edition in ["horizon", "bedrock", "java"] {
        let none = shard(data, &["launch", "--edition", edition]);
        assert_eq!(none.code, 3, "{}", none.stderr);
        let said = none.json["message"].as_str().unwrap();
        let command = said.split('`').nth(1).expect("a command in the message");
        // `docs/cli-json.md` gives the Java command in full.
        if edition == "java" {
            let docs = include_str!("../../docs/cli-json.md");
            let docs = docs.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(docs.contains(command), "the docs do not say `{command}`");
        }
        let filled = command
            .replace("<name>", "First")
            .replace("<version>", "1.21.1");
        let args: Vec<&str> = filled.split(' ').skip(1).collect();
        let made = shard(data, &args);
        // Without network a Horizon build cannot be downloaded: that is not a missing option.
        assert_ne!(
            made.json["error"], "invalid_input",
            "{edition}: `{command}` answers {}",
            made.json["message"]
        );
        if edition == "java" {
            assert_eq!(made.code, 0, "{}", made.stderr);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn lanzar_por_edicion() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();

    // With none of that edition: not_found with the command to create it.
    let vacio = shard(data, &["launch", "--edition", "horizon"]);
    assert_eq!(vacio.code, 3, "{}", vacio.stderr);
    assert_eq!(vacio.json["error"], "instance_not_found");
    assert_eq!(
        vacio.json["message"],
        "No horizon instances. Create one with `shard instance create <name> --edition horizon`."
    );
    // With no instance and no edition, clap asks for the instance.
    let nada = shard(data, &["launch"]);
    assert_eq!(nada.code, 2);

    // Two Bedrock ones: the most recently played wins; if none was played, the newest.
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

    // With an instance and another edition: conflict.
    let choque = shard(data, &["launch", "vieja", "--edition", "java", "--print"]);
    assert_eq!(choque.code, 2, "{}", choque.stderr);
    assert_eq!(choque.json["error"], "invalid_input");
    // The named instance with its own edition opens with no more ado.
    let igual = shard_con_motor(
        data,
        &["launch", "vieja", "--edition", "bedrock", "--print"],
    );
    assert_eq!(igual.code, 0, "{}", igual.stderr);
}

/// Bedrock takes neither a server nor an account from Shard: asking for one is an error, not a
/// game that opens as if nothing had been asked.
#[cfg(target_os = "linux")]
#[test]
fn launching_bedrock_rejects_server_and_account() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let create = [
        "instance",
        "create",
        "Roca",
        "--bedrock",
        "bedrock_on_linux",
    ];
    let r = shard(data, &create);
    assert_eq!(r.code, 0, "{}", r.stderr);
    for option in [["--server", "play.example.org"], ["--account", "nobody"]] {
        let r = shard_con_motor(data, &["launch", "roca", "--print", option[0], option[1]]);
        assert_eq!(r.code, 2, "{option:?}: {}", r.json);
        assert_eq!(r.json["error"], "invalid_input");
        assert!(
            r.json["detail"].to_string().contains(option[0]),
            "{}",
            r.json
        );
    }
}

/// A game that ended with no Shard watching it (opened with `--detach`) counts as the last one
/// played.
#[cfg(target_os = "linux")]
#[test]
fn launching_by_edition_counts_a_detached_game() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    for name in ["Before", "Detached"] {
        let create = ["instance", "create", name, "--bedrock", "bedrock_on_linux"];
        let r = shard(data, &create);
        assert_eq!(r.code, 0, "{}", r.stderr);
    }
    jugada(data, "before", 100);
    std::fs::write(
        data.join("instances/detached/.last_launch.json"),
        json!({"started_at": 200, "running": true}).to_string(),
    )
    .unwrap();
    assert_eq!(elegida(data, &["--edition", "bedrock"]), "detached");
}

/// `launch --print` with a fake `bedrock-on-linux` in the PATH: the folder (`cwd`) of the
/// instance it would open.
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

/// Like `shard`, with a `bedrock-on-linux` in the PATH so that the engine is "installed".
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

/// What `<dest>/shard/SKILL.md` is like before installing.
#[derive(Debug, Clone)]
enum Previa {
    Nada,
    Igual,
    /// A file with other content (hand-edited, CRLF, binary…).
    Editada(Vec<u8>),
    /// A link to a file outside with other content (Unix only).
    Enlace(Vec<u8>),
    /// A link that leads nowhere (Unix only).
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

    /// Whatever SKILL.md was there (nothing, the same one, edited, a live or broken link, with
    /// or without an old .bak): the skill ends up as a normal file, what was there before is
    /// saved without touching the target of a link, and a second install changes nothing.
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
        // The skill always ends up there, as a normal file (not a link).
        prop_assert_eq!(std::fs::read(&file).unwrap(), SKILL_MD.as_bytes());
        prop_assert!(!std::fs::symlink_metadata(&file).unwrap().is_symlink());

        if cambia && hay_algo {
            // What was there before is moved aside whole and the JSON says where.
            let Some(dijo) = r.json["backup"].as_str() else {
                return Err(TestCaseError::fail(format!("sin backup de lo anterior: {}", r.json)));
            };
            prop_assert_eq!(Path::new(dijo), bak.as_path());
            match &previa {
                Previa::Editada(b) => prop_assert_eq!(&std::fs::read(&bak).unwrap(), b),
                Previa::Enlace(b) => {
                    // It is the same link and the outside file stays as it was.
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
            // With nothing to move aside, the earlier .bak stays as it was.
            prop_assert_eq!(std::fs::read(&bak).ok(), bak_viejo.clone());
        }

        // Second time: nothing to change, and no new copy.
        let bak_tras_1 = std::fs::read(&bak).ok();
        let otra = shard(dir.path(), &["skill", "install", dest]);
        prop_assert_eq!(otra.code, 0, "{}", otra.stderr);
        prop_assert_eq!(&otra.json["changed"], &json!(false));
        prop_assert_eq!(&otra.json["backup"], &Value::Null);
        prop_assert_eq!(std::fs::read(&bak).ok(), bak_tras_1);
        prop_assert_eq!(std::fs::read(&file).unwrap(), SKILL_MD.as_bytes());
    }
}

/// Numeric Minecraft version: `1.m` or `1.m.p`.
fn mc_num(t: (u32, u32, u32)) -> String {
    if t.2 == 0 {
        format!("{}.{}", t.0, t.1)
    } else {
        format!("{}.{}.{}", t.0, t.1, t.2)
    }
}

/// Leaves the manifest with these versions in the cache (the last one is `latest`).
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

/// What is requested with `--mc`: a numeric version (one of the manifest's or not), a
/// prerelease or release candidate (`1.21-pre1`, `1.21.2-rc1`: real Mojang ids, which go
/// before their version) or something that is not a version number (a snapshot, a word).
#[derive(Debug, Clone)]
enum Pedida {
    Numerica((u32, u32, u32)),
    /// Base version, `pre` or `rc` and its number.
    Pre((u32, u32, u32), &'static str, u32),
    Otra(String),
}

proptest! {
    #![proptest_config(config(32))]

    /// Without network, with the manifest from the cache: a version that is in it comes out
    /// without a warning; one that is not in it and is later than the last known one is created
    /// with a warning (it may have been released after the cache was saved); any other one
    /// (earlier, snapshot, text) does not exist. A prerelease goes before its version:
    /// `1.21-pre1` is later than the last one only if `1.21` is.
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

/// `instance.json` made by hand in `instances/<folder>`; `false` if the folder already
/// exists (on a case-insensitive disk, another variant of the name).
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

/// Creating an instance whose id differs from another only in uppercase is its own error
/// (code 7, with `existing`); if there are already two like that on disk, `instance list`
/// gives them and warns.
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

    // No warning while there are not two.
    let l = shard(data, &["instance", "list"]);
    assert_eq!(l.code, 0, "{}", l.stderr);
    assert!(!l.stderr.contains("warnings"), "{}", l.stderr);
    if !instancia_a_mano(data, "mundo") {
        return; // Case-insensitive disk: the two do not fit.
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

    // With the default log (no RUST_LOG) the warning comes out once: with `--json` stderr is
    // only the `{"warnings": …}` line, and in text only the `aviso: …` line. Looking up by name
    // (`find_instance` rereads the list) does not warn.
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

    // Without builds: Horizon appears, with no engine detected and with an empty list of builds.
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
    // The Bedrock ones carry the same fields as `bedrock engines`, plus the edition.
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

    // With an installed build, Horizon detects it.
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
    // Horizon without network: the same error as `horizon install`.
    let r = shard(data, &["engines", "install", "horizon", "--dry-run"]);
    assert_eq!(r.code, 5, "{}", r.stderr);
    assert_eq!(r.json["error"], "offline");
}

/// `instance duplicate` creates another instance with its own id (without overwriting the
/// original) and `instance stop` with no game running does nothing and says so.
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

/// The `jvm-args` example of the help works as it is written there, without `--` before the
/// value. The other settings still take a mistyped flag for what it is.
#[test]
fn the_jvm_args_example_of_the_help_works() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let help = Command::new(env!("CARGO_BIN_EXE_shard"))
        .args(["instance", "set", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    let (_, after) = help
        .split_once("jvm-args: space-separated, e.g. \"")
        .unwrap();
    let (example, _) = after.split_once('"').unwrap();
    assert!(example.starts_with('-'), "{example}");

    let c = shard(data, &["instance", "create", "Pack", "--mc", "1.21.1"]);
    assert_eq!(c.code, 0, "{}", c.stderr);
    let set = |rest: &[&str]| shard(data, &[&["instance", "set", "pack"], rest].concat());
    for args in [&["jvm-args", example][..], &["jvm-args", "--", example]] {
        let r = set(args);
        assert_eq!(r.code, 0, "{args:?}: {}", r.stderr);
        assert_eq!(r.json["java"]["jvm_args"], json!([example]), "{args:?}");
        assert_eq!(set(&["jvm-args", "default"]).code, 0);
    }
    let r = set(&["jvm-args", "--add-modules=x -Xss2M"]);
    assert_eq!(
        r.json["java"]["jvm_args"],
        json!(["--add-modules=x", "-Xss2M"]),
        "{}",
        r.stderr
    );

    for args in [
        &["name", "--dry-run"][..],
        &["java-path", "-x"],
        &["name", "--dry-run", "--"],
    ] {
        let r = set(args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.json);
        assert!(r.stderr.contains(args[1]), "{args:?}: {}", r.stderr);
    }
    let shown = shard(data, &["instance", "show", "pack"]).json;
    assert_eq!(shown["name"], "Pack");
    assert_eq!(shown["java"]["path"], Value::Null);
    assert_eq!(set(&["name", "--", "-rf"]).json["name"], "-rf");
    // A hyphen alone is not a flag.
    assert_eq!(set(&["name", "-"]).json["name"], "-");
}

/// `shard` with a stdout or a stderr that nobody reads any more, like `shard … | head`.
fn with_closed_output(data: &Path, args: &[&str], stderr: bool) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shard"));
    cmd.arg("--data-dir")
        .arg(data)
        .arg("--offline")
        .args(args)
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "warn")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    if stderr {
        cmd.stderr(writer);
    } else {
        cmd.stdout(writer);
    }
    cmd.spawn().unwrap().wait_with_output().unwrap()
}

#[test]
fn a_reader_that_leaves_ends_the_command_quietly() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["paths"][..],
        &["--json", "paths"],
        &["skill", "show"],
        &["--json", "instance", "show", "none"],
    ] {
        let out = with_closed_output(dir.path(), args, false);
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{args:?}");
        assert_eq!(out.status.code(), Some(141), "{args:?}: {}", out.status);
    }
}

#[test]
fn a_log_that_nobody_reads_does_not_cut_the_command() {
    let dir = tempfile::tempdir().unwrap();
    // It is skipped with a line in the log.
    write(dir.path().join("instances/broken/instance.json"), "{");
    let out = with_closed_output(dir.path(), &["--json", "instance", "list"], true);
    assert!(out.status.success(), "{}", out.status);
    serde_json::from_slice::<Value>(&out.stdout).expect("the result");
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
        "compatible": null, "file": null, "version": null,
    });
    let status = shard(data, &["lan", "status", "humo"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    assert_eq!(status.json, off);
    let link = shard(data, &["lan", "link", "humo", "--wait", "5"]);
    assert_eq!(link.code, 0, "{}", link.stderr);
    assert_eq!(
        link.json,
        json!({"instance_id": "humo", "running": false, "domain": null, "invite": null})
    );
    let disabled = shard(data, &["lan", "off", "humo"]);
    assert_eq!(disabled.code, 0, "{}", disabled.stderr);
    assert_eq!(disabled.json, off);

    let setup = shard(data, &["lan", "setup", "humo", "--dry-run"]);
    assert_ne!(setup.code, 0);
    assert_eq!(setup.json["error"], "offline", "{}", setup.json);
}

/// `lan join` with codes that lead nowhere: each one has its error and its exit code, and nothing
/// is created, not even with `--prepare --anyway`.
#[test]
fn lan_join_rejects_bad_codes_before_the_network() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    for (code, kind, exit) in [
        ("hola", "invite_damaged", 2),
        (
            "quiet-otter.cl.e4mc.link fabric ../../x",
            "invite_damaged",
            2,
        ),
        ("play.example.org", "invite_not_e4mc", 2),
        ("quiet-otter.cl.e4mc.link", "offline", 5),
    ] {
        let r = shard(data, &["lan", "join", code, "--prepare", "--anyway"]);
        assert_eq!(r.json["error"], kind, "{code}: {}", r.json);
        assert_eq!(r.code, exit, "{code}");
    }
    let list = shard(data, &["instance", "list"]);
    assert_eq!(list.json, json!([]), "{}", list.stderr);
}

/// An instance that moved to a Minecraft version its active e4mc is not for: `lan status` does
/// not call it ready and `lan setup` gives `lan_unsupported`. Without Modrinth's answer, it is
/// not called incompatible.
#[test]
fn lan_status_of_an_e4mc_for_another_version() {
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
    let inst = data.join("instances/humo");
    write(inst.join("game/mods/e4mc.jar"), b"jar");
    let index = json!({"schema": 1, "files": [{
        "type": "mod", "file": "e4mc.jar", "enabled": true, "source": "modrinth",
        "project_id": "qANg5Jrr", "version_id": "RNDvrMAd", "version_number": "6.2.3-fabric-modern",
    }]});
    write(inst.join("content.json"), index.to_string().as_bytes());

    let unknown = shard(data, &["lan", "status", "humo"]).json;
    assert_eq!(unknown["compatible"], Value::Null, "{unknown}");
    assert_eq!(unknown["enabled"], true, "{unknown}");

    let api = "https://api.modrinth.com/v2";
    let list = "project/qANg5Jrr/version?include_changelog=false\
                &loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D";
    seed_http(data, &format!("{api}/{list}"), &json!([]));
    let build = json!({
        "id": "RNDvrMAd", "project_id": "qANg5Jrr", "game_versions": ["26.1", "26.3"],
        "loaders": ["fabric", "quilt"],
    });
    seed_http(data, &format!("{api}/version/RNDvrMAd"), &build);
    let status = shard(data, &["lan", "status", "humo"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    assert_eq!(
        status.json,
        json!({
            "instance_id": "humo", "installed": true, "enabled": false, "compatible": false,
            "file": "e4mc.jar", "version": "6.2.3-fabric-modern",
        })
    );
    let setup = shard(data, &["lan", "setup", "humo", "--dry-run"]);
    assert_eq!(setup.code, 7, "{}", setup.json);
    assert_eq!(setup.json["error"], "lan_unsupported", "{}", setup.json);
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

/// The error of a server without the EULA names the way to accept it: the app has no screen for
/// it.
#[test]
fn the_eula_error_says_how_to_accept_it() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Humo", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let r = shard(data, &["host", "create", "humo", "--name", "Con amigos"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let r = shard(data, &["host", "start", "con-amigos"]);
    assert_eq!(r.json["error"], "consent_required", "{}", r.json);
    let message = r.json["message"].as_str().unwrap();
    assert!(message.contains("shard host eula con-amigos"), "{message}");
}

/// Makes the server `con-amigos` and starts its supervisor, as `host start` does, with a `sh`
/// script in place of Minecraft. Returns the supervisor.
#[cfg(unix)]
fn supervised_server(data: &Path, script: &str) -> std::process::Child {
    use std::process::Stdio;
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Humo", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let r = shard(data, &["host", "create", "humo", "--name", "Con amigos"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let dir = data.join("hosting/con-amigos");
    std::fs::create_dir_all(dir.join("server")).unwrap();
    Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg(lcore::hosting::HOST_RUN_ARG)
        .arg(&dir)
        .args(["--", "/bin/sh", "-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// A server that says it is ready, takes invitations and ends when asked.
#[cfg(unix)]
const OBEDIENT_SERVER: &str = r#"
    echo '[Server thread/INFO]: Done (0.042s)! For help, type "help"'
    while read -r order _ name; do
        case "$order" in
            whitelist) echo "[Server thread/INFO]: Added $name to the whitelist" ;;
            stop) exit 0 ;;
        esac
    done"#;

#[cfg(unix)]
fn wait_until_ready(data: &Path) {
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while shard(data, &["host", "status", "con-amigos"]).json["ready"] != true {
        assert!(std::time::Instant::now() < limit, "the server is not ready");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The server only listens on 127.0.0.1 and has no public address yet: an invitation does not say
/// that the friend can join, and says who can reach the server.
#[cfg(unix)]
#[test]
fn an_invitation_without_an_address_says_who_can_reach_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let mut supervisor = supervised_server(data, OBEDIENT_SERVER);
    wait_until_ready(data);
    let said = plain(data, &["host", "invite", "con-amigos", "Ana"], &[]);
    let again = shard(data, &["host", "invite", "con-amigos", "Ana"]);
    let stopped = shard(data, &["host", "stop", "con-amigos"]);
    supervisor.wait().unwrap();
    assert_eq!(stopped.code, 0, "{} {}", stopped.json, stopped.stderr);
    assert_eq!(again.json["address"], Value::Null, "{}", again.json);
    assert!(said.contains("Ana"), "{said}");
    assert!(!said.contains("can join"), "{said}");
    assert!(said.contains("this computer"), "{said}");
}

/// A server that closed by itself is not one that the person stopped: `host status` says so and
/// where to look.
#[cfg(unix)]
#[test]
fn a_server_that_closed_by_itself_is_not_one_that_was_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let mut supervisor = supervised_server(data, OBEDIENT_SERVER);
    wait_until_ready(data);
    let r = shard(data, &["host", "stop", "con-amigos"]);
    supervisor.wait().unwrap();
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let status = ["host", "status", "con-amigos"];
    let stopped = plain(data, &status, &[]);
    assert!(!stopped.contains("host logs"), "{stopped}");

    let other = tempfile::tempdir().unwrap();
    let data = other.path();
    let mut supervisor = supervised_server(data, "echo 'Incompatible mods found!'; exit 1");
    supervisor.wait().unwrap();
    let record = std::fs::read(data.join("hosting/con-amigos/.run.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    assert_eq!(record["exit_code"], 1, "{record}");
    let crashed = plain(data, &status, &[]);
    assert_ne!(crashed, stopped, "a crash and a stop say the same");
    assert!(crashed.contains("shard host logs con-amigos"), "{crashed}");
    let json = shard(data, &status).json;
    assert_eq!(json["exit_code"], 1, "{json}");
}

/// Only the open app makes the automatic backups: turning them on says so, like the app does
/// under its switch.
#[test]
fn turning_on_automatic_backups_says_when_they_are_made() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Humo", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let said = plain(data, &["backup", "auto", "humo", "--enable"], &[]);
    assert!(said.contains("enabled"), "{said}");
    assert!(said.contains("open"), "{said}");
}

/// The date of a backup is in the time of the computer, like in the app, or says that it is UTC.
#[cfg(unix)]
#[test]
fn the_date_of_a_backup_is_local_or_says_utc() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Humo", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    // 24 December 2026, 23:02 in Mexico City (UTC-6).
    write(data.join("backups/humo/backup-1798174938.zip"), b"zip");
    let said = plain(
        data,
        &["backup", "list", "humo"],
        &[("TZ", "America/Mexico_City")],
    );
    assert!(said.contains("backup-1798174938"), "{said}");
    assert!(
        said.contains("2026-12-24 23:02") || said.contains("2026-12-25 05:02 UTC"),
        "{said}"
    );
}

/// A Fabric instance for `lan setup` with Modrinth's answers saved: a build of e4mc that fits
/// and has no dependencies.
fn seed_e4mc(data: &Path) {
    seed_manifest(data);
    let made = shard(
        data,
        &[
            "instance", "create", "Humo", "--mc", "1.21.1", "--loader", "fabric",
        ],
    );
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let api = "https://api.modrinth.com/v2/project/qANg5Jrr";
    seed_http(
        data,
        api,
        &json!({"id": "qANg5Jrr", "slug": "e4mc", "title": "e4mc", "description": "",
                "project_type": "mod"}),
    );
    seed_http(
        data,
        &format!(
            "{api}/version?include_changelog=false\
             &loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D"
        ),
        &json!([{
            "id": "RNDvrMAd", "project_id": "qANg5Jrr", "name": "e4mc 6", "version_number": "6",
            "version_type": "release", "date_published": "2026-01-01T00:00:00Z",
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "dependencies": [],
            "files": [{"url": "https://cdn.modrinth.com/data/qANg5Jrr/e4mc.jar",
                       "filename": "e4mc.jar", "primary": true, "size": 3,
                       "hashes": {"sha1": "da39a3ee5e6b4b0d3255bfef95601890afd80709"}}],
        }]),
    );
}

/// `lan setup --dry-run` says what it would install, in text too.
#[test]
fn lan_setup_dry_run_names_what_it_would_install() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_e4mc(data);
    let args = ["lan", "setup", "humo", "--dry-run"];
    let plan = shard(data, &args);
    assert_eq!(plan.code, 0, "{} {}", plan.json, plan.stderr);
    assert_eq!(plan.json["changed"], true, "{}", plan.json);
    assert_eq!(
        plan.json["install"]["installed"][0]["file"], "e4mc.jar",
        "{}",
        plan.json
    );
    let said = plain(data, &args, &[]);
    assert!(said.contains("e4mc"), "nothing said: {said:?}");
}

/// The dry run also names the e4mc it would install when it first removes an old one, or moves a
/// Vanilla instance to Fabric: if not, it reads as if it only removed the mod.
#[test]
fn lan_setup_dry_run_names_the_new_e4mc_when_it_replaces_or_switches() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_e4mc(data);
    let inst = data.join("instances/humo");
    write(inst.join("game/mods/e4mc-old.jar"), b"jar");
    let index = json!({"schema": 1, "files": [{
        "type": "mod", "file": "e4mc-old.jar", "enabled": true, "source": "modrinth",
        "project_id": "qANg5Jrr", "version_id": "OLDOLD00", "version_number": "5",
    }]});
    write(inst.join("content.json"), index.to_string().as_bytes());
    let replaced = plain(data, &["lan", "setup", "humo", "--dry-run"], &[]);
    let made = shard(data, &["instance", "create", "Vani", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let args = ["lan", "setup", "vani", "--switch-to-fabric", "--dry-run"];
    let switched = plain(data, &args, &[]);
    let install = "e4mc and the mods it needs would be installed";
    assert!(replaced.contains(install), "{replaced}");
    assert!(switched.contains(install), "{switched}");
    assert!(switched.contains("backup"), "{switched}");
}

/// `lan setup` says what it did in whole sentences.
#[test]
fn lan_setup_says_that_e4mc_was_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_e4mc(data);
    let inst = data.join("instances/humo");
    write(inst.join("game/mods/e4mc.jar.disabled"), b"jar");
    let index = json!({"schema": 1, "files": [{
        "type": "mod", "file": "e4mc.jar", "enabled": false, "source": "modrinth",
        "project_id": "qANg5Jrr", "version_id": "RNDvrMAd", "version_number": "6",
    }]});
    write(inst.join("content.json"), index.to_string().as_bytes());
    let would = plain(data, &["lan", "setup", "humo", "--dry-run"], &[]);
    assert!(would.contains("e4mc would be enabled again."), "{would}");
    let did = plain(data, &["lan", "setup", "humo"], &[]);
    assert!(did.contains("enabled"), "{did}");
    assert!(!did.contains("e4mc be enabled"), "{did}");
}

/// With the game open and without a working e4mc, opening the world to LAN gives no link:
/// `lan link` says what is missing, like `lan status`, and that the game has to be opened again:
/// the open one does not load it. `lan setup` says so too. With e4mc on, it says to open the world.
#[cfg(unix)]
#[test]
fn lan_link_says_that_e4mc_is_missing() {
    use std::os::unix::process::CommandExt;
    struct Game(std::process::Child);
    impl Drop for Game {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_e4mc(data);
    let inst = data.join("instances/humo");
    // A stand-in for the game: its command line names the folder of the instance.
    let open_game = || {
        let game = Game(
            Command::new("sh")
                .args(["-c", "read _"])
                .arg(inst.join("game"))
                .process_group(0)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let record =
            json!({"started_at": now, "pid": game.0.id(), "running": true, "ended_at": null});
        write(inst.join(".last_launch.json"), record.to_string());
        game
    };
    let game = open_game();

    let args = ["lan", "link", "humo"];
    let link = shard(data, &args);
    assert_eq!(link.json["running"], true, "{} {}", link.json, link.stderr);
    let mut said = vec![("not installed", plain(data, &args, &[]))];
    write(inst.join("game/mods/e4mc.jar.disabled"), b"jar");
    let index = json!({"schema": 1, "files": [{
        "type": "mod", "file": "e4mc.jar", "enabled": false, "source": "modrinth",
        "project_id": "qANg5Jrr", "version_id": "RNDvrMAd", "version_number": "6",
    }]});
    write(inst.join("content.json"), index.to_string());
    said.push(("turned off", plain(data, &args, &[])));
    for (state, text) in said {
        assert!(text.contains("shard lan setup humo"), "{state}: {text}");
        assert!(text.contains("open it again"), "{state}: {text}");
    }
    let setup = plain(data, &["lan", "setup", "humo"], &[]);
    assert!(setup.contains("open it again"), "{setup}");

    drop(game);
    let _game = open_game();
    let on = plain(data, &args, &[]);
    assert!(on.contains("open the world to LAN"), "{on}");
}

/// `import prism` without a path uses the launcher folder found on the machine (here only
/// Prism's Flatpak one); with two, it asks for one by name; with none, it says so.
#[cfg(target_os = "linux")]
#[test]
fn importar_prism_sin_ruta_usa_la_carpeta_encontrada() {
    let dir = tempfile::tempdir().unwrap();
    let (data, home) = (dir.path().join("datos"), dir.path().join("home"));
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(&data)
            .args(["--offline", "--json", "import", "prism", "--dry-run"])
            .env_remove("SHARD_DATA_DIR")
            .env_remove("FLATPAK_ID")
            .env("HOME", &home)
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("RUST_LOG", "off")
            .output()
            .expect("arranca shard");
        let json: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code(), json)
    };
    let instancia = |root: &Path, name: &str| {
        let dir = root.join("instances").join(name);
        std::fs::create_dir_all(dir.join(".minecraft")).unwrap();
        std::fs::write(dir.join("instance.cfg"), format!("name={name}\n")).unwrap();
        std::fs::write(
            dir.join("mmc-pack.json"),
            r#"{"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#,
        )
        .unwrap();
    };

    let (code, json) = run();
    assert_ne!(code, Some(0));
    assert_eq!(json["error"], "invalid_input", "{json}");

    let flatpak = home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher");
    instancia(&flatpak, "Flatpak");
    let (code, json) = run();
    assert_eq!(code, Some(0), "{json}");
    assert_eq!(json["instances"][0]["name"], "Flatpak", "{json}");

    instancia(&home.join(".local/share/PrismLauncher"), "Nativa");
    let (code, json) = run();
    assert_eq!(json["error"], "invalid_input", "{json}");
    let message = json["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("org.prismlauncher.PrismLauncher"),
        "{message}"
    );
    assert_ne!(code, Some(0));
}

/// `import curseforge` and `import modrinth-app` find their app, and with `--dry-run` say what
/// would come in without copying it.
#[cfg(target_os = "linux")]
#[test]
fn curseforge_and_modrinth_app_are_found_without_a_path() {
    let dir = tempfile::tempdir().unwrap();
    let (data, home) = (dir.path().join("datos"), dir.path().join("home"));
    let instance = home.join("Documents/curseforge/minecraft/Instances/Pack");
    std::fs::create_dir_all(&instance).unwrap();
    std::fs::write(
        instance.join("minecraftinstance.json"),
        r#"{"name":"Pack","gameVersion":"1.20.1","baseModLoader":{"name":"forge-47.2.0"}}"#,
    )
    .unwrap();
    let modrinth = home.join(".local/share/ModrinthApp");
    std::fs::create_dir_all(modrinth.join("profiles/Fabulous")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modrinth_app");
    for (from, to) in [
        ("instances.db", "app.db"),
        ("instances.db-wal", "app.db-wal"),
    ] {
        std::fs::copy(fixtures.join(from), modrinth.join(to)).unwrap();
    }
    for (source, name) in [("curseforge", "Pack"), ("modrinth-app", "Fabulous")] {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(&data)
            .args(["--offline", "--json", "import", source, "--dry-run"])
            .env_remove("SHARD_DATA_DIR")
            .env_remove("FLATPAK_ID")
            .env("HOME", &home)
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("RUST_LOG", "off")
            .output()
            .expect("arranca shard");
        let json: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        assert_eq!(out.status.code(), Some(0), "{source}: {json}");
        let found = json["instances"].as_array().unwrap();
        let folder = |i: &&Value| i["folder"] == name;
        let ours = found.iter().find(folder).expect("its instance");
        assert_eq!(ours["skipped_reason"], Value::Null, "{json}");
        assert!(ours["new_id"].is_string(), "{json}");
        assert_eq!(json["imported"], serde_json::json!([]), "{json}");
    }
    let instances = std::fs::read_dir(data.join("instances"));
    assert_eq!(instances.map_or(0, |entries| entries.count()), 0);
}

/// The loader is what makes an instance Bedrock and where its engine is saved: a Java one would
/// break it, and `loader bedrock` cannot bring the engine back.
#[test]
fn a_bedrock_instance_cannot_be_given_a_java_loader() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let r = shard(
        data,
        &[
            "instance",
            "create",
            "Bed",
            "--edition",
            "bedrock",
            "--engine",
            "bedrock_on_linux",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let before = shard(data, &["instance", "show", "bed"]).json;
    for loader in ["fabric", "vanilla"] {
        let r = shard(data, &["instance", "set", "bed", "loader", loader]);
        let after = shard(data, &["instance", "show", "bed"]).json;
        assert_eq!(after["game"], before["game"], "loader {loader}");
        assert_eq!(after["edition"], "bedrock", "loader {loader}");
        assert_eq!(r.code, 2, "loader {loader}: {}", r.json);
        assert_eq!(r.json["error"], "invalid_input");
    }
}

/// `horizon import <relative folder> --dry-run` looks at the same folder as the import.
#[cfg(unix)]
#[test]
fn horizon_import_dry_run_takes_a_relative_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for (exe, answer) in [
        (
            "horizon-client",
            include_str!("fixtures/horizon/client-launch-api.json"),
        ),
        (
            "horizon-prepare",
            include_str!("fixtures/horizon/prepare-launch-api.json"),
        ),
    ] {
        let exe = tmp.join("hz").join(exe);
        write(&exe, format!("#!/bin/sh\ncat <<'EOF'\n{answer}\nEOF\n"));
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let import = |folder: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .current_dir(tmp)
            .arg("--data-dir")
            .arg(tmp.join("data"))
            .args(["--offline", "--json", "horizon", "import", "--dry-run"])
            .arg(folder)
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let json: Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code(), json)
    };
    for folder in [tmp.join("hz"), "hz".into()] {
        let (code, json) = import(&folder);
        assert_eq!(code, Some(0), "{}: {json}", folder.display());
        assert_eq!(json["build"]["info"]["minecraft"], "26.3", "{json}");
    }
}

/// Without an account the message says so and how to add one, all in English.
#[test]
fn without_an_account_the_error_says_how_to_add_one() {
    let tmp = tempfile::tempdir().unwrap();
    seed_manifest(tmp.path());
    let created = shard(
        tmp.path(),
        &["instance", "create", "Demo", "--mc", "1.21.1"],
    );
    assert_eq!(created.code, 0, "{}", created.stderr);
    for args in [
        &["launch", "demo"][..],
        &["account", "refresh"],
        &["account", "profile"],
        &["skin", "reset"],
    ] {
        let r = shard(tmp.path(), args);
        assert_eq!(
            (r.code, &r.json["error"]),
            (3, &json!("account_not_found")),
            "{args:?}: {}",
            r.json
        );
        let message = r.json["message"].as_str().unwrap();
        assert!(!message.contains("activa)"), "{args:?}: {message}");
        assert!(
            message.contains("account add-offline"),
            "{args:?}: {message}"
        );
    }
}

/// `purge` and `restore` give the same error for an id that is not in the trash.
#[test]
fn purge_of_an_id_that_is_not_in_the_trash_says_it_does_not_exist() {
    let dir = tempfile::tempdir().unwrap();
    for cmd in ["restore", "purge"] {
        let r = shard(dir.path(), &["instance", cmd, "gone__1"]);
        assert_eq!(r.json["error"], "instance_not_found", "{cmd}: {}", r.json);
        assert_eq!(r.code, 3, "{cmd}");
    }
}

/// The text of `instance show` has every setting of the instance that is not the default one.
#[test]
fn instance_show_prints_the_window_the_java_and_the_dev_console() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let java = data.join("my-jdk").join("java");
    write(&java, "");
    let java = java.to_str().unwrap();
    let r = shard(data, &["instance", "create", "Pack", "--mc", "1.21.1"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    for (key, value) in [
        ("java-path", java),
        ("width", "1921"),
        ("height", "1083"),
        ("fullscreen", "true"),
        ("dev-console", "true"),
    ] {
        let r = shard(data, &["instance", "set", "pack", key, value]);
        assert_eq!(r.code, 0, "{key}: {}", r.json);
    }
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(["--offline", "instance", "show", "pack"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    for expected in ["my-jdk", "1921", "1083", "fullscreen", "console"] {
        assert!(text.contains(expected), "no {expected} in:\n{text}");
    }
}

/// `horizon create --dry-run` checks the name, as without `--dry-run`.
#[cfg(unix)]
#[test]
fn horizon_create_dry_run_checks_the_name() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    instalar_build_falsa(data, "v0.1.0");
    let real = shard(data, &["horizon", "create", " ", "--build", "v0.1.0"]);
    assert_eq!(real.json["error"], "invalid_input", "{}", real.json);
    let dry = shard(
        data,
        &["horizon", "create", " ", "--build", "v0.1.0", "--dry-run"],
    );
    assert_eq!(dry.json["error"], "invalid_input", "{}", dry.json);
    assert_eq!(dry.code, real.code);
}

/// Files that did not come from Modrinth or Horizon are not checked: with only those,
/// `content updates` does not say that everything is up to date (the app does not either).
#[test]
fn content_updates_does_not_vouch_for_files_it_does_not_check() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Mods", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{}", made.stderr);
    let mods = data.join("instances/mods/game/mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(mods.join("byhand.jar"), b"jar").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(["--offline", "content", "updates", "mods"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .expect("runs shard");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout, "These files are not checked for updates.\n");
}

/// A `settings.json` with a typo does not lock the instances: the commands work, say it and do not
/// write over the file.
#[test]
fn a_damaged_settings_file_is_said_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Humo", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let file = data.join("settings.json");
    let damaged = r#"{"language": "es" "default_memory_mb": 6144}"#;
    write(file.clone(), damaged.as_bytes());

    let r = shard(data, &["instance", "show", "humo"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let warnings = r.json["warnings"].to_string();
    assert!(warnings.contains("settings.json"), "{warnings}");
    let r = shard(data, &["settings", "set", "check-updates", "false"]);
    assert_eq!(r.json["error"], "json", "{}", r.json);
    assert_eq!(std::fs::read_to_string(file).unwrap(), damaged);
}

/// The help offers `default` for the settings of an instance: also for the two that are yes or no.
#[test]
fn instance_set_default_works_for_the_yes_or_no_settings() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Uno", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    for key in ["fullscreen", "dev-console"] {
        for value in ["true", "default"] {
            let r = shard(data, &["instance", "set", "uno", key, value]);
            assert_eq!(r.code, 0, "{key} {value}: {}", r.json);
        }
    }
    let now = shard(data, &["instance", "show", "uno"]).json;
    assert_eq!(now["window"]["fullscreen"], false, "{now}");
    assert_ne!(now["dev_console"], true, "{now}");
}

/// A language that Shard does not have is not "Saved.", because the app would ignore it. A code with a region works, as in the app (`i18n::resolve`), and saves the language.
#[test]
fn settings_set_language_rejects_a_language_shard_does_not_have() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    for (value, saved) in [
        ("es", json!("es")),
        ("en", json!("en")),
        ("en-US", json!("en")),
        ("es_ES", json!("es")),
        ("es-MX", json!("es")),
        ("EN", json!("en")),
        ("ru", json!("ru")),
        ("pt-PT", json!("pt")),
        ("none", json!(null)),
    ] {
        let r = shard(data, &["settings", "set", "language", value]);
        assert_eq!(r.code, 0, "{value}: {}", r.json);
        assert_eq!(r.json["language"], saved);
    }
    for value in ["english", "ja", "zh-CN", "system"] {
        let r = shard(data, &["settings", "set", "language", value]);
        assert_eq!(r.json["error"], "invalid_input", "{value}: {}", r.json);
        let message = r.json["message"].as_str().unwrap();
        assert!(
            message.contains("de|en|es|fr|it|pl|pt|ru|none"),
            "{message}"
        );
    }
}

/// In a terminal, `settings set-curseforge-key` asks for the key instead of waiting in silence.
/// Piped, it says nothing.
#[cfg(unix)]
#[test]
fn set_curseforge_key_asks_for_the_key_in_a_terminal() {
    use std::io::{Read, Write};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let run = |stdin: Stdio| {
        Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(dir.path())
            .args(["settings", "set-curseforge-key"])
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .stdin(stdin)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let (mut ours, mut theirs) = (0, 0);
    let null = std::ptr::null_mut();
    let opened = unsafe { libc::openpty(&mut ours, &mut theirs, null, null as _, null as _) };
    assert_eq!(opened, 0);
    let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs)) };
    let mut child = run(theirs.into());
    let mut stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut start = [0; 5];
        let _ = stderr.read_exact(&mut start);
        let _ = tx.send(start);
    });
    let asked = rx.recv_timeout(std::time::Duration::from_secs(20));
    // An empty line: the command ends.
    std::fs::File::from(ours).write_all(b"\n").unwrap();
    child.wait().unwrap();
    assert_eq!(asked.as_ref(), Ok(b"Paste"));

    let piped = run(Stdio::null()).wait_with_output().unwrap();
    let piped = String::from_utf8_lossy(&piped.stderr);
    assert!(!piped.contains("Paste"), "{piped}");
}

/// The memory fix takes out arguments that the player wrote: `--auto` says it, like `--fix`.
#[test]
fn doctor_auto_says_what_each_fix_did() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let created = shard(data, &["instance", "create", "Humo", "--mc", "1.21.1"]);
    assert_eq!(created.code, 0, "{}", created.stderr);
    let args = ["instance", "set", "humo", "jvm-args", "-Xmx512M"];
    let set = shard(data, &args);
    assert_eq!(set.code, 0, "{}", set.stderr);
    let logs = data.join("instances/humo/game/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let oom = "java.lang.OutOfMemoryError: Java heap space";
    std::fs::write(logs.join("latest.log"), oom).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(data)
        .args(["--offline", "doctor", "humo", "--auto"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("[DONE]"), "{said}");
    assert!(said.contains("Removed -Xmx512M"), "{said}");
}

/// With an active copy and a disabled one of the same name, `remove x.disabled` deletes the
/// disabled one (or refuses): never the active one, which nobody named.
#[test]
fn removing_the_disabled_copy_keeps_the_active_one() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(
        data,
        &[
            "instance", "create", "Demo", "--mc", "1.21.1", "--loader", "fabric",
        ],
    );
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let game = data.join("instances/demo/game");
    for (query, active, off) in [
        ("a.jar.disabled", "mods/a.jar", "mods/a.jar.disabled"),
        ("mod/b.jar.disabled", "mods/b.jar", "mods/b.jar.disabled"),
        (
            "W/c.zip.disabled",
            "saves/W/datapacks/c.zip",
            "saves/W/datapacks/.disabled/c.zip",
        ),
    ] {
        write(game.join(active), "active");
        write(game.join(off), "disabled");
        let r = shard(data, &["content", "remove", "demo", query]);
        assert!(game.join(active).exists(), "{query}: {}", r.json);
        assert_eq!(r.code != 0, game.join(off).exists(), "{query}: {}", r.json);
    }

    // What is known of the active one is not known of the copy.
    let entry = json!({
        "type": "mod", "file": "a.jar", "enabled": true, "source": "modrinth",
        "project_id": "P", "project_name": "Active", "version_id": "V", "version_number": "2.0"
    });
    write(
        data.join("instances/demo/content.json"),
        json!({"schema": 1, "files": [entry]}).to_string(),
    );
    write(game.join("mods/a.jar.disabled"), "disabled");
    let shown = shard(data, &["content", "list", "demo"]);
    assert!(shown.json.to_string().contains("Active"), "{}", shown.json);
    let r = shard(data, &["content", "remove", "demo", "a.jar.disabled"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    let (gone, null) = (&r.json, json!(null));
    assert_eq!(gone["file"], "a.jar", "{gone}");
    assert_eq!(
        (
            &gone["source"],
            &gone["project_id"],
            &gone["version_number"]
        ),
        (&json!("unknown"), &null, &null),
        "{gone}"
    );
}

/// `host update-mods` without the instance the server was made from (deleted, with another of a
/// similar name) or with its `mods/` or its `game/` on a disk that is not there fails and keeps the
/// server's mods.
#[test]
fn update_mods_without_its_instance_keeps_the_server_mods() {
    for gone in ["instance", "mods", "game"] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        seed_manifest(data);
        let made = shard(
            data,
            &[
                "instance", "create", "Survival", "--mc", "1.21.1", "--loader", "fabric",
            ],
        );
        assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
        let mods = data.join("instances/survival/game/mods");
        write(mods.join("lithium.jar"), fabric_jar("lithium", "*"));
        let r = shard(data, &["host", "create", "survival"]);
        assert_eq!(
            r.json["mods"]["copied"],
            json!(["lithium.jar"]),
            "{}",
            r.json
        );
        let copied = data.join("hosting/survival/server/mods/lithium.jar");
        assert!(copied.is_file());

        if gone == "instance" {
            let r = shard(data, &["instance", "duplicate", "survival"]);
            assert_eq!(r.json["id"], "survival-copia", "{}", r.json);
            let r = shard(data, &["instance", "delete", "survival"]);
            assert_eq!(r.code, 0, "{}", r.json);
        } else {
            #[cfg(not(unix))]
            continue;
            #[cfg(unix)]
            {
                let linked = data.join("instances/survival/game").join(match gone {
                    "game" => "",
                    mods => mods,
                });
                let linked = linked.components().as_path();
                std::fs::remove_dir_all(linked).unwrap();
                std::os::unix::fs::symlink(dir.path().join("unplugged"), linked).unwrap();
            }
        }
        let r = shard(data, &["host", "update-mods", "survival"]);
        assert!(copied.is_file(), "{gone}: {} {}", r.code, r.json);
        assert_ne!(r.code, 0, "{gone}: {}", r.json);
        if gone == "instance" {
            assert_eq!(r.json["error"], "instance_not_found", "{}", r.json);
        }
    }
}

/// An exact name wins over the start of the id of another server, as with instances and accounts.
#[test]
fn a_server_name_wins_over_the_id_prefix_of_another() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let server = |id: &str, name: &str| json!({"id": id, "name": name, "address": "example.org"});
    let list = json!({"schema": 1, "servers": [
        server("20bfe4d9-0000-4000-8000-000000000000", "1"),
        server("1a4e9387-0000-4000-8000-000000000000", "Friends"),
    ]});
    write(data.join("servers.json"), list.to_string());
    let r = shard(data, &["servers", "remove", "1"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    assert_eq!(r.json["name"], "1", "{}", r.json);
    let left = shard(data, &["servers", "list"]).json;
    assert_eq!(left[0]["name"], "Friends", "{left}");
}

/// Playing again a BedrockOnLinux instance whose first game is still open does not lose the time
/// of the first one: its record is overwritten by the new one.
#[cfg(target_os = "linux")]
#[test]
fn relaunching_an_open_bedrock_on_linux_game_keeps_the_time_of_the_first() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let bin = data.join("bin-falso");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("bedrock-on-linux");
    let play = "#!/bin/sh\n[ \"$1\" = play ] || { echo 'BedrockOnLinux 3.0.2'; exit 0; }\n\
                i=0; while [ $i -lt 12 ]; do echo tick; /bin/sleep 1; i=$((i+1)); done\n";
    std::fs::write(&exe, play).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let args = [
        "instance",
        "create",
        "Roca",
        "--edition",
        "bedrock",
        "--engine",
        "bedrock_on_linux",
    ];
    assert_eq!(shard(data, &args).code, 0);
    let first = run(data, &["launch", "roca", "--detach"], Some(&bin));
    assert_eq!(first.code, 0, "{} {}", first.json, first.stderr);
    std::thread::sleep(std::time::Duration::from_secs(6));
    let second = run(data, &["launch", "roca", "--detach"], Some(&bin));
    // The game that another Shard opened counts as open, also with this engine.
    assert_eq!(second.json["error"], "instance_running", "{}", second.json);
    let ended = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut played = Value::Null;
    while played.as_u64().unwrap_or(0) < 4 && std::time::Instant::now() < ended {
        std::thread::sleep(std::time::Duration::from_millis(500));
        played = shard(data, &["instance", "show", "roca"]).json["playtime_seconds"].clone();
    }
    assert!(
        played.as_u64().unwrap() >= 4,
        "the first game had 6 s: {played}"
    );
}

/// The same file in two folders: the message names the ones that work, as with an instance.
#[test]
fn a_file_in_two_folders_is_answered_with_the_ones_that_work() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Packs", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    let game = data.join("instances/packs/game");
    for folder in ["resourcepacks", "shaderpacks"] {
        std::fs::create_dir_all(game.join(folder)).unwrap();
        std::fs::write(game.join(folder).join("x.zip"), b"zip").unwrap();
    }

    for action in ["disable", "enable", "remove"] {
        let r = shard(data, &["content", action, "packs", "x.zip"]);
        assert_eq!(r.json["error"], "invalid_input", "{action}: {}", r.json);
        let message = r.json["message"].as_str().unwrap();
        for works in ["resourcepack/x.zip", "shader/x.zip"] {
            assert!(message.contains(works), "{action}: {message}");
        }
        assert!(!message.contains("mod/x.zip"), "{action}: {message}");
    }
    // Both are names that the command takes.
    for works in ["resourcepack/x.zip", "shader/x.zip"] {
        let r = shard(data, &["content", "disable", "packs", works]);
        assert_eq!(r.code, 0, "{works}: {}", r.json);
    }
}

/// `--edition horizon` does not answer with Java mods from Modrinth: it needs the Horizon registry
/// or a Horizon instance. The MCP tool does not take that value either.
#[cfg(unix)]
#[test]
fn content_of_edition_horizon_does_not_search_java_mods() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    let made = shard(data, &["instance", "create", "Uno", "--mc", "1.21.1"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);
    instalar_build_falsa(data, "v0.1.0");
    let made = shard(data, &["horizon", "create", "Hz", "--build", "v0.1.0"]);
    assert_eq!(made.code, 0, "{} {}", made.json, made.stderr);

    // These do go to the Horizon registry.
    for from in [&["--source", "horizon"][..], &["--instance", "hz"]] {
        let args = [&["content", "search", "x", "--edition", "horizon"], from].concat();
        let r = shard(data, &args);
        assert_eq!(r.json["error"], "offline", "{args:?}: {}", r.json);
        assert!(!r.json.to_string().contains("modrinth"), "{}", r.json);
    }
    // And a Horizon instance can still ask Modrinth, for its packs and shaders.
    let args = "content search x --edition horizon --instance hz --source modrinth --type shader";
    let r = shard(data, &args.split(' ').collect::<Vec<_>>());
    assert_eq!(r.json["error"], "offline", "{}", r.json);

    for command in ["search", "versions"] {
        for from in [&[][..], &["--instance", "uno"]] {
            let args = [&["content", command, "x", "--edition", "horizon"], from].concat();
            let r = shard(data, &args);
            assert_eq!(
                (r.code, &r.json["error"]),
                (2, &json!("invalid_input")),
                "{args:?}: {}",
                r.json
            );
        }
    }
}

/// An account asked for with an empty name (a variable without a value in a script) is not "no
/// account is selected": there is one, and adding another does not fix the command.
#[test]
fn an_empty_account_name_is_not_said_as_having_none() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    seed_manifest(data);
    for args in [
        &["instance", "create", "Uno", "--mc", "1.21.1"][..],
        &["account", "add-offline", "Steve"],
    ] {
        let r = shard(data, args);
        assert_eq!(r.code, 0, "{} {}", r.json, r.stderr);
    }
    let list = shard(data, &["account", "list"]).json;
    assert!(list["active"].is_string(), "{list}");

    for args in [
        &["account", "use", ""][..],
        &["account", "remove", ""],
        &["account", "refresh", ""],
        &["launch", "uno", "--account", ""],
    ] {
        let r = shard(data, args);
        assert!(matches!(r.code, 2 | 3), "{args:?}: {}", r.json);
        let message = r.json["message"].as_str().unwrap();
        assert!(
            !message.contains("no account is selected") && !message.contains("add-offline"),
            "{args:?}: {message}"
        );
    }
}

/// Without a keyring a Microsoft account cannot be saved: it is said before sending the person to
/// Microsoft's page, and with what is missing, not with a sentence of a library.
#[cfg(target_os = "linux")]
#[test]
fn a_sign_in_without_a_keyring_is_refused_before_going_to_microsoft() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let dir = tempfile::tempdir().unwrap();
    // Every request of the sign-in would come here.
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    std::thread::spawn(move || {
        for _connection in proxy.incoming() {
            seen.fetch_add(1, SeqCst);
        }
    });
    let bus = format!("unix:path={}", dir.path().join("no-bus").display());
    let shard = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(dir.path())
            .arg("--json")
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env("RUST_LOG", "off")
            .env("DBUS_SESSION_BUS_ADDRESS", &bus)
            .envs(["HTTPS_PROXY", "https_proxy"].map(|name| (name, &address)))
            .envs(["NO_PROXY", "no_proxy"].map(|name| (name, "")))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let json: Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code(), json)
    };

    let (code, error) = shard(&["account", "login"]);
    assert_eq!(
        (requests.load(SeqCst), code, &error["error"]),
        (0, Some(6), &json!("secrets")),
        "(requests to Microsoft, exit code, error): {error}"
    );
    let (_, clear) = shard(&["settings", "clear-curseforge-key"]);
    for error in [error, clear] {
        assert_eq!(error["error"], "secrets", "{error}");
        let message = error["message"].as_str().unwrap();
        assert!(
            message.to_lowercase().contains("keyring") && !message.contains("default store"),
            "it does not say what is missing: {message}"
        );
    }
}
