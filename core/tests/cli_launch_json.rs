//! `shard launch <instancia> --json` without `--detach`: if the CLI stops waiting for
//! the game (Ctrl+C), stdout still carries a single JSON document. With a fake Java (a
//! script that sleeps), no network.

#![cfg(unix)]

mod comun;

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use comun::{sha1_hex, write};
use serde_json::{Value, json};

fn shard(data: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_shard"));
    c.arg("--data-dir")
        .arg(data)
        .args(["--offline", "--json"])
        .env_remove("SHARD_DATA_DIR")
        .env("RUST_LOG", "off");
    c
}

fn ok(data: &Path, args: &[&str]) {
    let out = shard(data).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "shard {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// An already installed vanilla version, with no libraries or assets to download.
fn instala_version_falsa(data: &Path) {
    let cliente: &[u8] = b"jar del cliente";
    let indice = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let url = "http://sin-red.invalid/x";
    write(data.join("assets/indexes/falso.json"), &indice);
    write(data.join("versions/falso/falso.jar"), cliente);
    write(
        data.join("versions/falso/falso.json"),
        serde_json::to_vec(&json!({
            "id": "falso",
            "mainClass": "net.minecraft.client.main.Main",
            "minecraftArguments": "--username ${auth_player_name}",
            "downloads": { "client": { "url": url, "sha1": sha1_hex(cliente), "size": cliente.len() } },
            "assetIndex": { "id": "falso", "url": url, "sha1": sha1_hex(&indice), "size": indice.len() },
            "libraries": []
        }))
        .unwrap(),
    );
}

fn espera(mut cond: impl FnMut() -> bool, que: &str) {
    let limite = Instant::now() + Duration::from_secs(60);
    while !cond() {
        assert!(Instant::now() < limite, "tiempo agotado esperando {que}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whatever happens in the test, neither the CLI nor the fake Java stays alive.
struct Procesos {
    cli: Child,
    pidfile: PathBuf,
}

impl Drop for Procesos {
    fn drop(&mut self) {
        if let Some(juego) = std::fs::read_to_string(&self.pidfile)
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok())
        {
            // SAFETY: signal to the pid written by the fake game; if it no longer
            // exists, kill fails with no further effect.
            unsafe { libc::kill(juego, libc::SIGKILL) };
        }
        let _ = self.cli.kill();
        let _ = self.cli.wait();
    }
}

/// Without `--json`, `launch` shows the whole log of the game, also when whoever reads it (`less`)
/// is slower than the game: no line disappears in the middle.
#[test]
fn launch_shows_every_line_to_a_slow_reader() {
    const LINES: usize = 20_000;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    instala_version_falsa(&data);
    // Fake Java: writes a long log at once and closes.
    let pidfile = dir.path().join("game.pid");
    let java = dir.path().join("java");
    let script = format!(
        "#!/bin/sh\necho $$ > '{}'\nexec seq -f 'line %.0f' 1 {LINES}\n",
        pidfile.display()
    );
    write(&java, script);
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    let java = java.to_str().unwrap();
    ok(&data, &["account", "add-offline", "Player"]);
    ok(&data, &["instance", "create", "Fake", "--mc", "falso"]);
    ok(&data, &["instance", "set", "fake", "java-path", java]);

    let mut processes = Procesos {
        cli: Command::new(env!("CARGO_BIN_EXE_shard"))
            .arg("--data-dir")
            .arg(&data)
            .args(["--offline", "launch", "fake"])
            .env_remove("SHARD_DATA_DIR")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        pidfile,
    };
    // The reader stops until the game has written everything, like `less` on its first screen.
    let log = data.join("instances/fake/logs/latest.log");
    let last = format!("line {LINES}\n");
    let written = || std::fs::read_to_string(&log).is_ok_and(|t| t.ends_with(&last));
    espera(written, "the game to write its log");
    let mut stdout = String::new();
    let mut output = processes.cli.stdout.take().unwrap();
    output.read_to_string(&mut stdout).unwrap();
    assert!(processes.cli.wait().unwrap().success());

    let seen: Vec<usize> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("line ")?.parse().ok())
        .collect();
    let gap = seen.windows(2).find(|v| v[1] != v[0] + 1);
    assert!(
        seen.len() == LINES && gap.is_none(),
        "{} of {LINES} lines came out; first gap: {gap:?}",
        seen.len()
    );
}

#[test]
fn ctrl_c_mientras_el_juego_sigue_deja_un_documento() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    let tmp = dir.path();
    instala_version_falsa(&data);

    // Fake Java: records its pid and goes to sleep.
    let pidfile = tmp.join("juego.pid");
    let java = tmp.join("java");
    write(
        &java,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 120\n",
            pidfile.display()
        )
        .as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    ok(&data, &["account", "add-offline", "Jugador"]);
    ok(&data, &["instance", "create", "Falsa", "--mc", "falso"]);
    ok(
        &data,
        &[
            "instance",
            "set",
            "falsa",
            "java-path",
            java.to_str().unwrap(),
        ],
    );

    let mut cmd = shard(&data);
    cmd.args(["launch", "falsa"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: it only calls signal(2), which is safe between fork and exec. With SIGINT
    // ignored from the start, one that arrives before the CLI installs its Ctrl+C handler
    // does not kill it: it is retried until it exits.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut procesos = Procesos {
        cli: cmd.spawn().unwrap(),
        pidfile: pidfile.clone(),
    };
    espera(|| pidfile.exists(), "a que arranque el juego");
    let mut estado = None;
    espera(
        || {
            estado = procesos.cli.try_wait().unwrap();
            if estado.is_none() {
                // SAFETY: signal to a child of ours that we have not reaped yet.
                unsafe { libc::kill(procesos.cli.id() as i32, libc::SIGINT) };
            }
            estado.is_some()
        },
        "a que la CLI salga",
    );

    let mut stdout = String::new();
    procesos
        .cli
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    assert_eq!(estado.and_then(|e| e.code()), Some(0));
    let docs: Vec<Value> = serde_json::Deserializer::from_str(&stdout)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| panic!("stdout no es JSON ({e}): {stdout:?}"));
    assert_eq!(docs.len(), 1, "stdout: {stdout:?}");
    assert_eq!(docs[0]["instance_id"], "falsa", "{}", docs[0]);
    assert!(docs[0]["game_id"].is_number(), "{}", docs[0]);
}

/// The JSON that `shard args` prints.
fn read(data: &Path, args: &[&str]) -> Value {
    let out = shard(data).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "shard {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A game of `id` that started `ago` seconds ago with `launch --detach` and was closed now, with
/// no Shard open: its record still says that it is running.
fn detached_game_that_ended(data: &Path, id: &str, ago: u64) {
    let mut gone = Command::new("true").spawn().unwrap();
    gone.wait().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let dir = data.join("instances").join(id);
    write(dir.join("game/logs/latest.log"), "Stopping!\n");
    write(
        dir.join(".last_launch.json"),
        json!({"started_at": now - ago, "pid": gone.id(), "running": true, "ended_at": null})
            .to_string(),
    );
}

/// `launch --edition` opens the last one played, also when that game was detached and ended with
/// no Shard open.
#[test]
fn launch_edition_counts_a_detached_game_that_ended() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    instala_version_falsa(&data);
    let java = dir.path().join("java");
    write(&java, "#!/bin/sh\n");
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    let java = java.to_str().unwrap();
    ok(&data, &["account", "add-offline", "Jugador"]);
    for id in ["uno", "dos"] {
        ok(&data, &["instance", "create", id, "--mc", "falso"]);
        ok(&data, &["instance", "set", id, "java-path", java]);
    }
    // «uno» is played and followed until it closes; «dos», later and detached.
    ok(&data, &["launch", "uno"]);
    detached_game_that_ended(&data, "dos", 0);
    let file = data.join("instances/uno/instance.json");
    let mut uno: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let played = uno["last_played"].as_i64().expect("«uno» was played");
    uno["last_played"] = json!(played - 3600);
    write(&file, uno.to_string());

    let cmd = read(&data, &["launch", "--edition", "java", "--print"]);
    let cwd = cmd["cwd"].as_str().unwrap();
    assert!(cwd.ends_with("instances/dos/game"), "it opens {cwd}");
}

/// `instance show` gives the same play time as `instance list`.
#[test]
fn instance_show_counts_a_detached_game_that_ended() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    ok(&data, &["instance", "create", "uno", "--mc", "falso"]);
    detached_game_that_ended(&data, "uno", 600);

    let shown = read(&data, &["instance", "show", "uno"]);
    let listed = read(&data, &["instance", "list"]);
    assert!(listed[0]["playtime_seconds"].as_u64().unwrap() >= 600);
    for field in ["playtime_seconds", "last_played"] {
        assert_eq!(shown[field], listed[0][field], "{field}");
    }
}

/// A Minecraft that writes no `logs/latest.log` (1.6.4 and older) still counts its play time
/// when nobody watched it: the log that Shard keeps of its output says until when it ran.
#[test]
fn a_detached_game_without_its_own_log_counts_its_play_time() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    instala_version_falsa(&data);
    let done = dir.path().join("done");
    let java = dir.path().join("java");
    write(
        &java,
        format!(
            "#!/bin/sh\nfor i in 1 2 3 4; do echo line $i; sleep 1; done\necho bye\n: > '{}'\n",
            done.display()
        )
        .as_bytes(),
    );
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    ok(&data, &["account", "add-offline", "Jugador"]);
    ok(&data, &["instance", "create", "Falsa", "--mc", "falso"]);
    let java = java.to_str().unwrap();
    ok(&data, &["instance", "set", "falsa", "java-path", java]);

    ok(&data, &["launch", "falsa", "--detach"]);
    let log = data.join("instances/falsa/logs/latest.log");
    espera(
        || done.exists() && std::fs::read_to_string(&log).is_ok_and(|t| t.contains("bye")),
        "a que acabe el juego",
    );
    // The process may take a moment to disappear after its last line.
    std::thread::sleep(Duration::from_millis(500));
    ok(&data, &["instance", "list"]);

    let json = |file: &str| -> Value {
        let path = data.join("instances/falsa").join(file);
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let record = json(".last_launch.json");
    assert_eq!(record["running"], false, "{record}");
    let seconds = json("instance.json")["playtime_seconds"].as_u64();
    assert!(seconds.is_some_and(|s| s >= 3), "{seconds:?} s, {record}");
}

/// A Java given with a path relative to the current folder is the one that runs: the game starts in
/// its own folder.
#[test]
fn a_relative_java_path_opens_the_game() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("datos");
    instala_version_falsa(&data);
    let java = dir.path().join("jdk/bin/java");
    write(&java, "#!/bin/sh\nexit 0\n");
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    ok(&data, &["account", "add-offline", "Jugador"]);
    ok(&data, &["instance", "create", "Falsa", "--mc", "falso"]);

    for path in [java.to_str().unwrap(), "./jdk/bin/java"] {
        for args in [
            &["instance", "set", "falsa", "java-path", path][..],
            &["launch", "falsa"],
        ] {
            let out = shard(&data)
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{path}: shard {args:?}: {}",
                String::from_utf8_lossy(&out.stdout)
            );
        }
    }
}
