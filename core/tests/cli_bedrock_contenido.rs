//! `shard content import|list|enable|disable|remove` on a BedrockOnLinux Bedrock
//! instance, seen from the outside. Everything uses a temporary data directory, `HOME`
//! and `XDG_DATA_HOME`, and an empty `PATH`: no real engine is detected or opened. Linux
//! only (it is the system where BedrockOnLinux exists).
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

struct Run {
    code: i32,
    json: Value,
    stderr: String,
}

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn data(&self) -> PathBuf {
        self.dir.path().join("datos")
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// `Minecraft Bedrock` inside the BedrockOnLinux Wine prefix.
    fn root(&self) -> PathBuf {
        self.home().join(
            ".local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
        )
    }

    fn shard(&self, args: &[&str]) -> Run {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(self.data())
            .args(["--offline", "--json"])
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env("HOME", self.home())
            .env("XDG_DATA_HOME", self.home().join(".local/share"))
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env("PATH", self.dir.path().join("sin-programas"))
            .env("RUST_LOG", "off")
            .output()
            .expect("arranca shard");
        let stdout = String::from_utf8_lossy(&out.stdout);
        Run {
            code: out.status.code().expect("código de salida"),
            json: serde_json::from_str(&stdout).unwrap_or(Value::Null),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn file(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = self.dir.path().join("entrada").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (n, data) in entries {
            zip.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        path
    }
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

const BP: &str = "11111111-1111-4111-8111-111111111111";

fn manifest() -> Vec<u8> {
    json!({
        "format_version": 2,
        "header": {"name": "Armas", "uuid": BP, "version": [1, 2, 0]},
        "modules": [{"type": "data", "uuid": "99999999-9999-4999-8999-999999999999", "version": [1, 0, 0]}],
    })
    .to_string()
    .into_bytes()
}

#[test]
fn importar_listar_activar_y_quitar_en_bedrock_on_linux() {
    let env = Env {
        dir: tempfile::tempdir().unwrap(),
    };
    let create = env.shard(&[
        "instance",
        "create",
        "Bedrock",
        "--bedrock",
        "bedrock_on_linux",
    ]);
    assert_eq!(create.code, 0, "{}", create.stderr);

    // Without the engine folder: a clear error, nothing touched.
    let pack = env.file("Armas.mcpack", &[("manifest.json", &manifest())]);
    let sin_juego = env.shard(&["content", "import", "bedrock", s(&pack)]);
    assert_eq!(sin_juego.code, 2, "{}", sin_juego.stderr);
    assert_eq!(sin_juego.json["error"], "invalid_input");
    assert!(
        sin_juego.json["message"]
            .as_str()
            .unwrap()
            .contains("Open the game once"),
        "{}",
        sin_juego.json
    );

    // The prefix with one account and one world.
    let account = env.root().join("Users/4242/games/com.mojang");
    std::fs::create_dir_all(account.join("minecraftpe")).unwrap();
    std::fs::write(account.join("minecraftpe/options.txt"), "x").unwrap();
    let world = account.join("minecraftWorlds/Ab12Cd34Ef56");
    std::fs::create_dir_all(world.join("db")).unwrap();
    std::fs::write(world.join("level.dat"), "nbt").unwrap();
    std::fs::write(world.join("levelname.txt"), "Survival").unwrap();

    // Import and enable in the same step.
    let imp = env.shard(&[
        "content",
        "import",
        "bedrock",
        s(&pack),
        "--world",
        "Survival",
    ]);
    assert_eq!(imp.code, 0, "{}", imp.stderr);
    assert_eq!(imp.json["installed"][0]["kind"], "behavior_pack");
    assert_eq!(
        imp.json["installed"][0]["file"],
        "behavior_packs/Armas_11111111"
    );
    assert_eq!(
        imp.json["activated"],
        json!(["behavior_packs/Armas_11111111"])
    );
    assert_eq!(imp.json["world"], "minecraftWorlds/Ab12Cd34Ef56");
    let carpeta = env
        .root()
        .join("Users/Shared/games/com.mojang/behavior_packs/Armas_11111111");
    assert!(carpeta.join("manifest.json").is_file());
    let activos: Value =
        serde_json::from_slice(&std::fs::read(world.join("world_behavior_packs.json")).unwrap())
            .unwrap();
    assert_eq!(activos, json!([{"pack_id": BP, "version": [1, 2, 0]}]));

    // Repeating changes nothing.
    let otra = env.shard(&["content", "import", "bedrock", s(&pack)]);
    assert_eq!(otra.code, 0, "{}", otra.stderr);
    assert_eq!(otra.json["installed"], json!([]));
    assert!(
        otra.json["skipped"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("Already installed")
    );

    // Listar.
    let list = env.shard(&["content", "list", "bedrock"]);
    assert_eq!(list.code, 0, "{}", list.stderr);
    let items = list.json.as_array().unwrap();
    let bp = items
        .iter()
        .find(|c| c["type"] == "behavior_pack")
        .expect("el pack");
    assert_eq!(bp["file"], "behavior_packs/Armas_11111111");
    assert_eq!(bp["name"], "Armas");
    assert_eq!(bp["version"], "1.2.0");
    assert_eq!(bp["uuid"], BP);
    assert_eq!(bp["worlds"], json!(["minecraftWorlds/Ab12Cd34Ef56"]));
    let w = items
        .iter()
        .find(|c| c["type"] == "world")
        .expect("el mundo");
    assert_eq!(w["name"], "Survival");

    // Desactivar y activar piden mundo.
    let sin_mundo = env.shard(&[
        "content",
        "disable",
        "bedrock",
        "behavior_packs/Armas_11111111",
    ]);
    assert_eq!(sin_mundo.code, 2);
    assert_eq!(sin_mundo.json["error"], "invalid_input");
    let off = env.shard(&[
        "content",
        "disable",
        "bedrock",
        "behavior_packs/Armas_11111111",
        "--world",
        "Survival",
    ]);
    assert_eq!(off.code, 0, "{}", off.stderr);
    assert_eq!(off.json["worlds"], json!([]));
    let activos: Value =
        serde_json::from_slice(&std::fs::read(world.join("world_behavior_packs.json")).unwrap())
            .unwrap();
    assert_eq!(activos, json!([]));
    let on = env.shard(&[
        "content",
        "enable",
        "bedrock",
        "behavior_packs/Armas_11111111",
        "--world",
        "minecraftWorlds/Ab12Cd34Ef56",
    ]);
    assert_eq!(on.code, 0, "{}", on.stderr);
    assert_eq!(on.json["worlds"], json!(["minecraftWorlds/Ab12Cd34Ef56"]));

    // Remove: the folder and the world entry; worlds are not removed.
    let mundo = env.shard(&[
        "content",
        "remove",
        "bedrock",
        "minecraftWorlds/Ab12Cd34Ef56",
    ]);
    assert_eq!(mundo.code, 2);
    assert_eq!(mundo.json["error"], "invalid_input");
    assert!(world.join("level.dat").is_file());
    let rm = env.shard(&[
        "content",
        "remove",
        "bedrock",
        "behavior_packs/Armas_11111111",
    ]);
    assert_eq!(rm.code, 0, "{}", rm.stderr);
    assert!(!carpeta.exists());
    let activos: Value =
        serde_json::from_slice(&std::fs::read(world.join("world_behavior_packs.json")).unwrap())
            .unwrap();
    assert_eq!(activos, json!([]));
    let list = env.shard(&["content", "list", "bedrock"]);
    assert_eq!(list.json.as_array().unwrap().len(), 1);
}

#[test]
fn en_java_no_cambia_nada_y_world_no_vale() {
    let env = Env {
        dir: tempfile::tempdir().unwrap(),
    };
    let create = env.shard(&["instance", "create", "Java", "--mc", "1.21.1"]);
    assert_eq!(create.code, 0, "{}", create.stderr);

    let zip = env.file("Textura.zip", &[("pack.mcmeta", b"{}")]);
    let imp = env.shard(&["content", "import", "java", s(&zip)]);
    assert_eq!(imp.code, 0, "{}", imp.stderr);
    assert_eq!(imp.json["file"], "Textura.zip");
    assert!(
        env.data()
            .join("instances/java/game/resourcepacks/Textura.zip")
            .is_file()
    );
    let list = env.shard(&["content", "list", "java"]);
    assert_eq!(list.json[0]["kind"], "resourcepack");

    let con_mundo = env.shard(&["content", "import", "java", s(&zip), "--world", "x"]);
    assert_eq!(con_mundo.code, 2);
    assert_eq!(con_mundo.json["error"], "invalid_input");
    let con_mundo = env.shard(&["content", "disable", "java", "Textura.zip", "--world", "x"]);
    assert_eq!(con_mundo.code, 2);
    assert_eq!(con_mundo.json["error"], "invalid_input");
    let off = env.shard(&["content", "disable", "java", "Textura.zip"]);
    assert_eq!(off.code, 0, "{}", off.stderr);
    assert_eq!(off.json["enabled"], false);
}

/// Bedrock `content search|versions|install` go to CurseForge: without a key they fail
/// before the network, and anything Java-only (`--mc`, `--source modrinth`, `--type mod`)
/// gives `invalid_input`.
#[test]
fn curseforge_de_bedrock_sin_clave_y_con_opciones_de_java() {
    let env = Env {
        dir: tempfile::tempdir().unwrap(),
    };
    let create = env.shard(&[
        "instance",
        "create",
        "Bedrock",
        "--bedrock",
        "bedrock_on_linux",
    ]);
    assert_eq!(create.code, 0, "{}", create.stderr);
    let java = env.shard(&["instance", "create", "Java", "--mc", "1.21.1"]);
    assert_eq!(java.code, 0, "{}", java.stderr);

    // Without a key (or without a keyring on this machine), it never reaches the network.
    for args in [
        &["content", "search", "armas", "--edition", "bedrock"][..],
        &[
            "content",
            "search",
            "armas",
            "--instance",
            "bedrock",
            "--type",
            "world",
        ],
        &["content", "versions", "42", "--edition", "bedrock"],
    ] {
        let r = env.shard(args);
        let error = r.json["error"].as_str().unwrap_or_default().to_owned();
        assert!(
            ["curseforge_key_missing", "secrets"].contains(&error.as_str()),
            "{args:?}: {}",
            r.json
        );
    }

    for args in [
        &[
            "content",
            "search",
            "armas",
            "--edition",
            "bedrock",
            "--mc",
            "1.21.1",
        ][..],
        &[
            "content",
            "search",
            "armas",
            "--edition",
            "bedrock",
            "--source",
            "modrinth",
        ],
        &[
            "content",
            "search",
            "armas",
            "--edition",
            "bedrock",
            "--type",
            "mod",
        ],
        &["content", "search", "armas", "--type", "addon"],
        &[
            "content",
            "search",
            "armas",
            "--edition",
            "bedrock",
            "--instance",
            "java",
        ],
        &[
            "content", "install", "bedrock", "42", "--source", "modrinth",
        ],
    ] {
        let r = env.shard(args);
        assert_eq!(r.code, 2, "{args:?}: {}", r.stderr);
        assert_eq!(r.json["error"], "invalid_input", "{args:?}");
    }
}

/// A Bedrock instance with one world in the engine's folder.
fn bedrock_with_a_world() -> Env {
    let env = Env {
        dir: tempfile::tempdir().unwrap(),
    };
    let create = env.shard(&["instance", "create", "Bedrock", "--edition", "bedrock"]);
    assert_eq!(create.code, 0, "{}", create.stderr);
    let account = env.root().join("Users/4242/games/com.mojang");
    std::fs::create_dir_all(account.join("minecraftpe")).unwrap();
    std::fs::write(account.join("minecraftpe/options.txt"), "x").unwrap();
    let world = account.join("minecraftWorlds/Ab12Cd34Ef56");
    std::fs::create_dir_all(world.join("db")).unwrap();
    std::fs::write(world.join("level.dat"), "nbt").unwrap();
    std::fs::write(world.join("levelname.txt"), "Survival").unwrap();
    let list = env.shard(&["content", "list", "bedrock"]);
    assert_eq!(list.json[0]["name"], "Survival", "{}", list.stderr);
    env
}

/// The backups are only for Java: on Bedrock they would save nothing, so they are refused.
#[test]
fn a_bedrock_backup_is_refused() {
    let env = bedrock_with_a_world();
    let r = env.shard(&["backup", "create", "bedrock"]);
    assert_eq!(r.json["error"], "invalid_input", "{}", r.json);
    assert_eq!(r.code, 2, "{}", r.stderr);
    let list = env.shard(&["backup", "list", "bedrock"]);
    assert_eq!(list.json, json!([]));
}

/// Nor can automatic backups be turned on there.
#[test]
fn bedrock_automatic_backups_are_refused() {
    let env = bedrock_with_a_world();
    let r = env.shard(&["backup", "auto", "bedrock", "--enable"]);
    assert_eq!(r.json["error"], "invalid_input", "{}", r.json);
    assert_eq!(r.code, 2, "{}", r.stderr);
    // Whoever turned them on before can turn them off.
    let r = env.shard(&["backup", "auto", "bedrock", "--disable"]);
    assert_eq!(r.json["auto"], false, "{}", r.stderr);
}

/// `world` only knows Java worlds: it does not say that Bedrock has none.
#[test]
fn world_list_does_not_say_that_bedrock_has_no_worlds() {
    let env = bedrock_with_a_world();
    let r = env.shard(&["world", "list", "bedrock"]);
    assert_eq!(r.json["error"], "invalid_input", "{}", r.json);
}

/// The Doctor does not check Bedrock (the app says so): it does not call it healthy.
#[test]
fn the_doctor_does_not_call_bedrock_healthy() {
    let env = bedrock_with_a_world();
    for args in [&["doctor", "bedrock"][..], &["doctor", "bedrock", "--auto"]] {
        let r = env.shard(args);
        assert_eq!(r.json["error"], "invalid_input", "{args:?}: {}", r.json);
    }
}

/// `content updates` never looks at Bedrock content: it does not say that it is up to date.
#[test]
fn content_updates_does_not_call_bedrock_up_to_date() {
    let env = bedrock_with_a_world();
    let out = Command::new(env!("CARGO_BIN_EXE_shard"))
        .arg("--data-dir")
        .arg(env.data())
        .args(["--offline", "content", "updates", "bedrock"])
        .env_remove("SHARD_DATA_DIR")
        .env("HOME", env.home())
        .env("XDG_DATA_HOME", env.home().join(".local/share"))
        .env("PATH", env.dir.path().join("sin-programas"))
        .env("RUST_LOG", "off")
        .output()
        .expect("runs shard");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout, "Bedrock content is not checked for updates.\n");
}
