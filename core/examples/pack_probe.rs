//! Installs one modpack with the core and prints, as JSON, how far it got: the pack is read,
//! its files and overrides are placed, the loader and the game are installed and
//! `Core::prepare_launch`, the one of the real launch, chooses the Java and builds the command.
//! The game is never started.
//!
//! `prepare_launch` asks for an account: it gets an offline one that only exists in the data
//! folder of the probe. Nothing logs in.
//!
//! `tools/modpack-lab/lab.py` runs it once per pack. By hand:
//!
//! ```sh
//! cargo run -p lcore --example pack_probe -- <data dir> <pack.mrpack or URL> [sha1]
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lcore::content::{Content, ContentEndpoints};
use lcore::download::Verify;
use lcore::launch::LaunchOptions;
use lcore::secrets::MemoryStore;
use lcore::{Core, Error, Options, Result, java};
use serde_json::{Value, json};

/// The stages that ran, in order. The first one that fails is the last.
#[derive(Default)]
struct Stages(Vec<Value>);

impl Stages {
    async fn run<T>(&mut self, name: &str, step: impl Future<Output = Result<T>>) -> Option<T> {
        let start = Instant::now();
        let result = step.await;
        let mut stage = json!({
            "name": name,
            "ok": result.is_ok(),
            "seconds": (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
        });
        if let Err(e) = &result {
            stage["error"] = error_json(e);
        }
        self.0.push(stage);
        result.ok()
    }
}

fn error_json(e: &Error) -> Value {
    json!({
        "kind": e.kind(),
        "cause": e.cause(),
        "message": e.to_string(),
        "detail": e.detail(),
    })
}

/// The offline account of the data folder, which several packs can share.
async fn lab_account(core: &Core) -> Result<String> {
    const NAME: &str = "lab";
    let accounts = core.accounts().await?.accounts;
    Ok(match accounts.into_iter().find(|a| a.name == NAME) {
        Some(account) => account.id,
        None => core.add_offline_account(NAME).await?.id,
    })
}

/// What the pack asked for and what it got. Each stage fills in its part of `out`.
async fn probe(
    core: &Core,
    pack: &str,
    sha1: Option<&str>,
    stages: &mut Stages,
    out: &mut Value,
) -> Option<()> {
    let content = Content::new(core.clone(), ContentEndpoints::default());
    let preview = stages
        .run("read", content.preview_modpack(pack, None))
        .await?;
    out["preview"] = json!({
        "format": preview.format,
        "name": preview.name,
        "game": preview.game,
        "files_total": preview.files_total,
    });

    let installed = stages
        .run("files", content.install_modpack_sha1(pack, None, sha1))
        .await?;
    let instance = installed.instance.clone();
    let game_dir = core.instance_game_dir(&instance.id).ok()?;
    out["install"] = json!({
        "instance": instance.id,
        "game_dir": game_dir,
        "game": instance.game,
        "files_total": installed.files_total,
        "files_downloaded": installed.files_downloaded,
        "overrides_extracted": installed.overrides_extracted,
        "warnings": installed.warnings,
    });

    // The Doctor reads the metadata of the jars: missing and clashing dependencies.
    if let Some(report) = stages.run("mods", core.diagnose(&instance.id)).await {
        out["doctor"] = json!(report.diagnoses);
    }

    let version_id = stages
        .run("loader", core.prepare_loader(&instance.game))
        .await?;
    out["version_id"] = json!(version_id);
    let game = stages
        .run("game", core.install_version(&version_id, Verify::Full))
        .await?;

    let command = async {
        let options = LaunchOptions {
            account: Some(lab_account(core).await?),
            ..Default::default()
        };
        core.prepare_launch(&instance.id, &options).await
    };
    let (_, command) = stages.run("command", command).await?;
    out["command"] = json!({
        "program": command.program,
        "args": command.args,
        "cwd": command.cwd,
        "main_class": game.version.main_class,
        "client_jar": game.client_jar,
        "classpath": game.classpath,
    });
    let java = stages.run("java", java::probe(&command.program)).await?;
    out["java"] = json!({
        "wanted": game.version.java_major(),
        "chosen": { "path": java.path, "version": java.version, "major": java.major },
    });
    Some(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (data_dir, pack, sha1) = match args.as_slice() {
        [data, pack] => (data, pack, None),
        [data, pack, sha1] => (data, pack, Some(sha1.as_str())),
        _ => {
            eprintln!("usage: pack_probe <data dir> <pack.mrpack or URL> [sha1]");
            return 2.into();
        }
    };
    let mut stages = Stages::default();
    let mut out = json!({});
    let options = Options {
        data_dir: Some(PathBuf::from(Path::new(data_dir))),
        // No system keyring: nothing here has secrets.
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Default::default()
    };
    let complete = match stages.run("open", Core::open(options)).await {
        Some(core) => probe(&core, pack, sha1, &mut stages, &mut out)
            .await
            .is_some(),
        None => false,
    };
    out["complete"] = json!(complete);
    out["stages"] = Value::Array(stages.0);
    println!("{out}");
    0.into()
}
