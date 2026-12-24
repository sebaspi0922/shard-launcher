//! LAB: leaves a data folder ready to try friends on Linux with no Minecraft and no network.
//! Everything is invented: the account, its session (it expires in an hour) and the game, which is
//! a script that writes the log lines that Shard reads and shows how it was opened.
//!
//! `cargo run -p lcore --example lab_friends_seed -- DATA_DIR PLAYER INSTANCE_NAME [LANGUAGE]`
//!
//! It writes the session in the system's keyring: run it inside `dbus-run-session` with a keyring
//! of its own, never in the person's session.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use lcore::auth::{Account, AccountKind};
use lcore::content::{ContentFile, ContentIndex};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Options};
use minecraft_auth::java::JavaAuthManager;
use minecraft_auth::msa::MsaToken;
use serde_json::json;
use sha1::{Digest, Sha1};

const MC: &str = "1.21.4";
const LOADER: &str = "0.16.10";
/// e4mc on Modrinth.
const E4MC: &str = "qANg5Jrr";

/// The game: with an address it joins; without one it opens its world to LAN.
const GAME: &str = r#"#!/bin/bash
say() { echo "[$(date +%T)] [Server thread/INFO] $1"; }
server=""
while [ $# -gt 0 ]; do
  if [ "$1" = --quickPlayMultiplayer ]; then server=$2; fi
  shift
done
if [ -n "$server" ]; then
  say "(Minecraft) Connecting to $server"
  text="Simulated Minecraft

--quickPlayMultiplayer
$server"
else
  sleep "${LAB_WORLD_AFTER:-6}"
  say "(e4mc) Domain assigned: brave-otter.lab.e4mc.link"
  text="Simulated Minecraft

World open to LAN
brave-otter.lab.e4mc.link"
fi
if command -v xmessage >/dev/null; then
  exec xmessage -name minecraft -title "Simulated Minecraft" -buttons "" -timeout 600 "$text"
fi
exec sleep 600
"#;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().expect("a folder"))?;
    Ok(std::fs::write(path, bytes)?)
}

fn sha1(bytes: &[u8]) -> String {
    hex::encode(Sha1::digest(bytes))
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, player, name, rest @ ..] = args.as_slice() else {
        return Err("DATA_DIR PLAYER INSTANCE_NAME [LANGUAGE]".into());
    };
    let core = Core::open(Options {
        data_dir: Some(dir.into()),
        offline: true,
        ..Options::default()
    })
    .await?;

    let uuid = uuid::Uuid::new_v4();
    let id = uuid.simple().to_string();
    let until = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64 + 3_600_000;
    let manager = JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
        expire_time_ms: until,
        access_token: "INVENTED".into(),
        refresh_token: Some("INVENTED".into()),
    });
    let mut session = manager.to_json().await?;
    session["minecraft_token"] = json!({
        "expire_time_ms": until,
        "token_type": "Bearer",
        "access_token": "INVENTED_GAME_TOKEN",
    });
    session["minecraft_profile"] = json!({ "id": uuid, "name": player });
    keyring::Entry::new("shard.sisu", &id)?.set_password(&session.to_string())?;

    let mut accounts = core.accounts().await?;
    accounts.schema = 1;
    accounts.active = Some(id.clone());
    accounts.accounts.push(Account {
        id,
        name: player.clone(),
        kind: AccountKind::Msa,
        skin_url: None,
        added_at: 1,
        last_used: None,
        extra: Default::default(),
    });
    write(
        &core.paths().accounts_file(),
        &serde_json::to_vec_pretty(&accounts)?,
    )?;
    if let Some(lang) = rest.first() {
        core.update_settings(|s| s.language = Some(lang.clone()))
            .await?;
    }

    // Vanilla and Fabric already installed, with nothing to download.
    let versions = core.paths().versions_dir();
    let (jar, index) = (b"not the game".as_slice(), br#"{"objects":{}}"#.as_slice());
    write(&core.paths().assets_dir().join("indexes/lab.json"), index)?;
    write(&versions.join(MC).join(format!("{MC}.jar")), jar)?;
    let url = "http://lab.invalid/x";
    let vanilla = json!({
        "id": MC,
        "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "arguments": {
            "game": [
                "--username", "${auth_player_name}",
                {
                    "rules": [{
                        "action": "allow",
                        "features": { "is_quick_play_multiplayer": true },
                    }],
                    "value": ["--quickPlayMultiplayer", "${quickPlayMultiplayer}"],
                },
            ],
            "jvm": [],
        },
        "downloads": { "client": { "url": url, "sha1": sha1(jar), "size": jar.len() } },
        "assetIndex": { "id": "lab", "url": url, "sha1": sha1(index), "size": index.len() },
        "libraries": [],
    });
    write(
        &versions.join(MC).join(format!("{MC}.json")),
        &serde_json::to_vec(&vanilla)?,
    )?;
    let fabric = format!("fabric-loader-{LOADER}-{MC}");
    write(
        &versions.join(&fabric).join(format!("{fabric}.json")),
        &serde_json::to_vec(&json!({
            "id": fabric,
            "inheritsFrom": MC,
            "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [],
        }))?,
    )?;

    let java = core.paths().root().join("lab/java");
    write(&java, GAME.as_bytes())?;
    #[cfg(unix)]
    std::fs::set_permissions(&java, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;

    let instance = core
        .create_instance(NewInstance {
            name: name.clone(),
            game: GameVersion {
                mc: MC.into(),
                loader: LoaderKind::Fabric,
                loader_version: Some(LOADER.into()),
                extra: Default::default(),
            },
        })
        .await?;
    core.update_instance(&instance.id, |i| i.java.path = Some(java))
        .await?;
    let mods = core.instance_dir(&instance.id)?.join("game/mods");
    let e4mc = b"not e4mc".as_slice();
    write(&mods.join("e4mc-lab.jar"), e4mc)?;
    let index = ContentIndex {
        files: vec![ContentFile {
            kind: "mod".into(),
            file: "e4mc-lab.jar".into(),
            enabled: true,
            source: "modrinth".into(),
            project_id: Some(E4MC.into()),
            project_name: Some("e4mc".into()),
            version_id: None,
            version_number: Some("lab".into()),
            sha1: Some(sha1(e4mc)),
            url: None,
            category: None,
        }],
        ..ContentIndex::default()
    };
    write(
        &core.instance_dir(&instance.id)?.join("content.json"),
        &serde_json::to_vec_pretty(&index)?,
    )?;
    println!("{}", instance.id);
    Ok(())
}
