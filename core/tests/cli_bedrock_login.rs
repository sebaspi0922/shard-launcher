//! `shard bedrock login` and the Xbox sign-in state of BedrockOnLinux, seen from the outside,
//! with a fake `bedrock-on-linux`: nothing signs in. Temporary data, `HOME` and
//! `XDG_DATA_HOME`, and a `PATH` with only the fake engine: no real BedrockOnLinux (or
//! `flatpak`) is found. Without `--offline`, which `bedrock login` refuses. Linux only (the
//! system where BedrockOnLinux exists).
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};

struct Run {
    code: i32,
    json: Value,
    stdout: String,
    stderr: String,
}

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        let env = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(env.bin()).unwrap();
        env
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("datos")
    }

    fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// What the last `play` left: Xbox Live signed out.
    fn marker(&self) -> PathBuf {
        self.data().join("bedrock/bol-xbox-signed-out")
    }

    fn args_log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("args.log")).unwrap_or_default()
    }

    fn shard(&self, args: &[&str]) -> Run {
        let out = Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(self.data())
            .args(args)
            .env_remove("SHARD_DATA_DIR")
            .env("HOME", self.home())
            .env("XDG_DATA_HOME", self.home().join(".local/share"))
            .env("PATH", self.bin())
            .env("RUST_LOG", "off")
            .output()
            .expect("arranca shard");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        Run {
            code: out.status.code().expect("código de salida"),
            json: serde_json::from_str(&stdout).unwrap_or(Value::Null),
            stdout,
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// A `bedrock-on-linux` of version `version` whose `login` runs `login`. Shell builtins
    /// only: the `PATH` has nothing else. It records its arguments in `args.log`.
    fn bol(&self, version: &str, login: &str) {
        self.bol_play(version, login, "exit 2");
    }

    /// [`Env::bol`] whose `play` also runs `play`.
    fn bol_play(&self, version: &str, login: &str, play: &str) {
        use std::os::unix::fs::PermissionsExt;
        let exe = self.bin().join("bedrock-on-linux");
        let log = self.dir.path().join("args.log");
        std::fs::write(
            &exe,
            format!(
                "#!/bin/sh\n[ -n \"$SHARD_FAKE_PROBE\" ] && exit 0\necho \"$*\" >> '{}'\ncase \"$1\" in\n  --version) echo 'BedrockOnLinux {version}';;\n  login)\n{login}\n;;\n  store-login) echo 'ok     A Microsoft account is already linked for the download.';;\n  play)\n{play}\n;;\n  *) exit 2;;\nesac\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A fork of another test thread may still hold the file open for writing (ETXTBSY):
        // it is run once until it can be.
        for _ in 0..100 {
            match Command::new(&exe).env("SHARD_FAKE_PROBE", "1").status() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                r => {
                    r.unwrap();
                    return;
                }
            }
        }
        panic!("{} sigue ocupado", exe.display());
    }

    /// `sign_in_needed` of BedrockOnLinux in `bedrock engines` and in `engines status`.
    fn sign_in_needed(&self) -> (Value, Value) {
        let bol = |list: &Value| {
            list.as_array()
                .expect("lista")
                .iter()
                .find(|e| e["id"] == "bedrock_on_linux")
                .expect("BedrockOnLinux")
                .get("sign_in_needed")
                .cloned()
                .unwrap_or(Value::Null)
        };
        let a = self.shard(&["--json", "bedrock", "engines"]);
        let b = self.shard(&["--json", "engines", "status", "--edition", "bedrock"]);
        assert_eq!((a.code, b.code), (0, 0), "{}{}", a.stderr, b.stderr);
        (bol(&a.json), bol(&b.json))
    }
}

/// Already linked: exit 0, the marker goes and the engine status says so.
#[test]
fn ya_vinculada_quita_el_aviso() {
    let env = Env::new();
    env.bol(
        "3.0.2",
        "echo 'ok     A Microsoft account is already linked.'",
    );
    std::fs::create_dir_all(env.marker().parent().unwrap()).unwrap();
    std::fs::write(env.marker(), "").unwrap();
    assert_eq!(env.sign_in_needed(), (json!(true), json!(true)));
    let text = env.shard(&["bedrock", "engines"]);
    assert!(
        text.stdout
            .contains("Xbox Live signed out: run `shard bedrock login`"),
        "{}",
        text.stdout
    );

    let r = env.shard(&["--json", "bedrock", "login"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        r.json,
        json!({"engine": "bedrock_on_linux", "already_linked": true})
    );
    // With `--json` stderr does not carry BoL's lines (`docs/cli-json.md`, "Output").
    assert!(!r.stderr.contains("already linked"), "{}", r.stderr);
    assert!(!env.marker().exists());
    assert_eq!(env.sign_in_needed(), (json!(false), json!(false)));
    let ordenes: Vec<String> = env
        .args_log()
        .lines()
        .filter(|l| *l != "--version")
        .map(str::to_owned)
        .collect();
    // The last launch may have missed the account of the download, which `login` does not look at.
    assert_eq!(ordenes, ["login", "store-login"]);
}

/// Linked now, in text mode: BoL's lines on stderr as they arrive, the result on stdout.
#[test]
fn en_texto_muestra_lo_que_dice_bedrock_on_linux() {
    let env = Env::new();
    env.bol(
        "3.0.2",
        "echo 'info   Sign in to your Microsoft account for Xbox Live \u{2026}'\necho 'ok     Microsoft account linked (Xbox Live)'",
    );
    let r = env.shard(&["bedrock", "login"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("Sign in to your Microsoft account for Xbox Live"),
        "{}",
        r.stderr
    );
    assert!(r.stdout.contains("Signed in to Xbox Live."), "{}", r.stdout);
}

/// The window was closed: `auth_unexpected` (6) with BoL's reason, and the marker stays.
#[test]
fn ventana_cerrada_es_auth_unexpected() {
    let env = Env::new();
    env.bol(
        "3.0.2",
        "echo \"error  The Microsoft sign-in window was closed before sign-in finished. Click 'Sign in' to try again.\"\nexit 1",
    );
    std::fs::create_dir_all(env.marker().parent().unwrap()).unwrap();
    std::fs::write(env.marker(), "").unwrap();
    let r = env.shard(&["--json", "bedrock", "login"]);
    assert_eq!(r.code, 6, "{}", r.stdout);
    assert_eq!(r.json["error"], "auth_unexpected", "{}", r.json);
    assert_eq!(r.json["exit_code"], 6);
    let msg = r.json["message"].as_str().unwrap();
    assert!(msg.contains("window was closed"), "{msg}");
    assert!(msg.contains("BedrockOnLinux"), "{msg}");
    assert!(env.marker().exists());
}

/// Without the engine, or with one from before 3.0.0: `invalid_input` (2), nothing runs.
#[test]
fn sin_motor_o_antiguo_es_invalid_input() {
    let env = Env::new();
    let r = env.shard(&["--json", "bedrock", "login"]);
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert_eq!(r.json["error"], "invalid_input");
    assert!(
        r.json["message"]
            .as_str()
            .unwrap()
            .contains("shard bedrock install bedrock_on_linux"),
        "{}",
        r.json
    );

    env.bol("2.3.1", "exit 0");
    let r = env.shard(&["--json", "bedrock", "login"]);
    assert_eq!(r.code, 2, "{}", r.stdout);
    assert_eq!(r.json["error"], "invalid_input");
    assert!(!env.args_log().contains("login"), "{}", env.args_log());
}

/// With `--offline`, `offline` (5) before looking for the engine.
#[test]
fn sin_red_es_offline() {
    let env = Env::new();
    env.bol("3.0.2", "exit 0");
    let r = env.shard(&["--offline", "--json", "bedrock", "login"]);
    assert_eq!(r.code, 5, "{}", r.stdout);
    assert_eq!(r.json["error"], "offline");
    assert!(!env.args_log().contains("login"), "{}", env.args_log());
}

/// `shard launch` (text mode, followed until the game closes) of a BedrockOnLinux whose `play`
/// says the account was signed out: the `note:` on stderr, the marker, and the line of
/// `engines status`. A signed-in `play` clears it again.
#[test]
fn launch_sin_sesion_avisa_en_texto() {
    let env = Env::new();
    let play = "if [ -e '{linked}' ]; then\n  echo 'info   Starting Minecraft \u{2026} your account is already linked; join your server from the Servers tab.'\nelse\n  echo 'warn   Signed out by this update: Xbox Live now signs in another way, so the account an earlier version linked has to sign in once more.'\n  echo 'info   Sign in with:  bedrock-on-linux login'\n  echo 'info   Starting Minecraft \u{2026}'\nfi";
    let linked = env.dir.path().join("linked");
    env.bol_play(
        "3.0.2",
        "exit 0",
        &play.replace("{linked}", &linked.display().to_string()),
    );
    let r = env.shard(&[
        "instance",
        "create",
        "Roca",
        "--edition",
        "bedrock",
        "--engine",
        "bedrock_on_linux",
    ]);
    assert_eq!(r.code, 0, "{}", r.stderr);

    let r = env.shard(&["launch", "roca"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(
        r.stderr
            .contains("note: BedrockOnLinux is signed out of Xbox Live"),
        "{}",
        r.stderr
    );
    assert!(
        r.stderr.contains("Sign in with: shard bedrock login"),
        "{}",
        r.stderr
    );
    assert!(!r.stdout.contains("note:"), "{}", r.stdout);
    assert!(env.marker().exists());
    let text = env.shard(&["engines", "status", "--edition", "bedrock"]);
    assert_eq!(text.code, 0, "{}", text.stderr);
    assert!(
        text.stdout
            .contains("Xbox Live signed out: run `shard bedrock login`"),
        "{}",
        text.stdout
    );

    // Signed in from BedrockOnLinux itself: the next launch says nothing and clears it.
    std::fs::write(&linked, "").unwrap();
    let r = env.shard(&["launch", "roca"]);
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(!r.stderr.contains("note:"), "{}", r.stderr);
    assert!(!env.marker().exists());
    let text = env.shard(&["engines", "status", "--edition", "bedrock"]);
    assert!(
        !text.stdout.contains("Xbox Live signed out"),
        "{}",
        text.stdout
    );
}

/// Shard as an AppImage: its runtime leaves `APPIMAGE`, `APPDIR`, `ARGV0` and `OWD` in the
/// environment. BedrockOnLinux takes `APPIMAGE` for its own file and points its shortcuts at it.
#[test]
fn the_appimage_variables_of_shard_do_not_reach_the_engine() {
    let env = Env::new();
    env.bol("3.0.2", "exit 0");
    // The same fake, noting also those variables.
    let exe = env.bin().join("bedrock-on-linux");
    let seen = env.dir.path().join("env.log");
    let script = std::fs::read_to_string(&exe).unwrap().replace(
        "case \"$1\" in\n",
        &format!(
            "echo \"$1=$APPIMAGE$APPDIR$ARGV0$OWD\" >> '{}'\ncase \"$1\" in\n  setup|versions|play) exit 0;;\n",
            seen.display()
        ),
    );
    std::fs::write(&exe, script).unwrap();
    let shard = |args: &str| {
        let bin = std::path::Path::new(env!("CARGO_BIN_EXE_shard"));
        let out = Command::new(bin)
            .arg("--data-dir")
            .arg(env.data())
            .args(args.split(' '))
            .env_remove("SHARD_DATA_DIR")
            .env("HOME", env.home())
            .env("XDG_DATA_HOME", env.home().join(".local/share"))
            .env("PATH", env.bin())
            .env("RUST_LOG", "off")
            .env("APPIMAGE", env.dir.path().join("Shard.AppImage"))
            .env("APPDIR", bin.parent().unwrap())
            .env("ARGV0", "Shard.AppImage")
            .env("OWD", env.dir.path())
            .output()
            .expect("shard starts");
        assert!(
            out.status.success(),
            "{args}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    shard("instance create Roca --edition bedrock --engine bedrock_on_linux --build 1.26.70.3");
    shard("launch roca");
    shard("bedrock versions bedrock_on_linux");
    shard("bedrock login");
    let seen = std::fs::read_to_string(&seen).unwrap();
    for command in ["--version", "versions", "setup", "play", "login"] {
        assert!(seen.contains(&format!("{command}=")), "{seen}");
    }
    assert!(seen.lines().all(|l| l.ends_with('=')), "{seen}");
}
