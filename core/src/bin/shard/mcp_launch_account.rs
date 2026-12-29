//! `launch_instance` with `account` and `account_type`: which account reaches the game, that the
//! selected one stays, and that no answer shows more of the accounts than their name and type.
//! Fake accounts, secrets in memory, and scripts that play the Java and the Horizon client.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lcore::Options;
use lcore::instance::Instance;
use lcore::secrets::{MemoryStore, SecretStore};
use minecraft_auth::java::JavaAuthManager;
use minecraft_auth::msa::MsaToken;
use serde_json::{Value, json};
use sha1::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const PREMIUM: &str = "11111111222233334444555555555555";
const TOKEN: &str = "MINECRAFT_TOKEN";
/// In `accounts.json` and in no answer: what a newer Shard saved, and the skin.
const EXTRA: &str = "SAVED_BY_A_NEWER_SHARD";
const SKIN_URL: &str = "http://textures.invalid/skin";

fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let path = path.as_ref();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// A script that can already be run: `cp` writes it, so no thread that forks here keeps it open.
fn script(path: &Path, text: &str) {
    let draft = path.with_extension("draft");
    write(&draft, text);
    std::fs::set_permissions(&draft, std::fs::Permissions::from_mode(0o755)).unwrap();
    let copied = std::process::Command::new("cp")
        .arg(&draft)
        .arg(path)
        .status();
    assert!(copied.unwrap().success());
}

/// A Microsoft session that is still good: it needs no network.
async fn microsoft_session(name: &str) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let later = i64::try_from(now.as_millis()).unwrap() + 3_600_000;
    let manager = JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
        expire_time_ms: later,
        access_token: "MSA_ACCESS".into(),
        refresh_token: Some("MSA_REFRESH".into()),
    });
    let mut session = manager.to_json().await.unwrap();
    session["minecraft_token"] =
        json!({"expire_time_ms": later, "token_type": "Bearer", "access_token": TOKEN});
    session["minecraft_profile"] =
        json!({"id": "11111111-2222-3333-4444-555555555555", "name": name});
    session.to_string()
}

struct Env {
    dir: tempfile::TempDir,
    secrets: Arc<MemoryStore>,
    shard: Shard,
}

impl Env {
    async fn new(offline: bool) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::default());
        let core = Core::open(Options {
            data_dir: Some(dir.path().join("data")),
            secrets: Some(secrets.clone()),
            offline,
            ..Options::default()
        })
        .await
        .unwrap();
        let shard = Shard::new(core);
        Env {
            dir,
            secrets,
            shard,
        }
    }

    fn core(&self) -> &Core {
        &self.shard.core
    }

    /// What the fake game received.
    fn received(&self) -> PathBuf {
        self.dir.path().join("received")
    }

    /// A Java instance whose client is already there (or comes from `client`), with a Java that
    /// writes down its arguments.
    async fn java(&self, client: Option<&str>) -> Instance {
        let paths = self.core().paths();
        let sha1 = |data: &[u8]| hex::encode(sha1::Sha1::digest(data));
        let index = br#"{"objects":{}}"#;
        write(paths.assets_dir().join("indexes/none.json"), index);
        let version = json!({
            "id": "fake",
            "mainClass": "Main",
            "minecraftArguments":
                "--username ${auth_player_name} --uuid ${auth_uuid} --accessToken ${auth_access_token}",
            "downloads": {"client": {
                "url": client.unwrap_or("http://client.invalid/x"), "sha1": sha1(b"jar"), "size": 3,
            }},
            "assetIndex": {"id": "none", "url": "http://index.invalid/x",
                           "sha1": sha1(index), "size": index.len()},
            "libraries": [],
        });
        let versions = paths.versions_dir().join("fake");
        write(versions.join("fake.json"), version.to_string());
        if client.is_none() {
            write(versions.join("fake.jar"), "jar");
        }
        let java = self.dir.path().join("java");
        let out = self.received();
        script(
            &java,
            &format!(
                "#!/bin/sh\necho \"$@\" > '{0}.part'\nmv '{0}.part' '{0}'\n",
                out.display()
            ),
        );
        let new = NewInstance {
            name: "Fake".into(),
            game: GameVersion {
                mc: "fake".into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        };
        let instance = self.core().create_instance(new).await.unwrap();
        self.core()
            .update_instance(&instance.id, |i| i.java.path = Some(java))
            .await
            .unwrap()
    }

    /// Adds a Microsoft account, not selected, with `session` in the keyring.
    async fn microsoft(&self, name: &str, session: Option<&str>) {
        if let Some(session) = session {
            self.secrets.set("shard.sisu", PREMIUM, session).unwrap();
        }
        let file = self.core().paths().accounts_file();
        let mut saved: Value = std::fs::read(&file)
            .map(|b| serde_json::from_slice(&b).unwrap())
            .unwrap_or_else(|_| json!({"schema": 1, "active": null, "accounts": []}));
        saved["accounts"].as_array_mut().unwrap().push(json!({
            "id": PREMIUM, "name": name, "kind": "msa", "skin_url": SKIN_URL,
            "added_at": 1_234_567_890, "last_used": 1_234_567_891, "email": EXTRA,
        }));
        write(file, saved.to_string());
    }

    async fn selected(&self) -> Option<String> {
        self.core().accounts().await.unwrap().active
    }

    /// Calls the tool. Whatever it answers, the selected account stays and nothing of an account
    /// but its name and type is in the answer.
    async fn launch(&self, args: Value) -> Result<Value, Value> {
        let selected = self.selected().await;
        let args_text = args.to_string();
        let args = serde_json::from_value(args).unwrap();
        let answer = self.shard.launch_instance(Parameters(args)).await.unwrap();
        let answer = serde_json::to_value(&answer).unwrap();
        let text = answer["content"][0]["text"].as_str().unwrap();
        assert_eq!(self.selected().await, selected, "{args_text}: {text}");
        let mut private: Vec<String> = [EXTRA, SKIN_URL, "123456789", TOKEN, "MSA_"]
            .map(str::to_owned)
            .into();
        for a in self.core().accounts().await.unwrap().accounts {
            private.push(a.id[..8].to_owned());
        }
        for p in private {
            assert!(!text.contains(&p), "{args_text}: {p} is in {text}");
        }
        let body = serde_json::from_str(text).unwrap();
        if answer["isError"] == json!(true) {
            Err(body)
        } else {
            Ok(body)
        }
    }

    /// The same, for a call that has to fail before the game: `(error, message)`.
    async fn refused(&self, args: Value) -> (String, String) {
        let text = args.to_string();
        let body = self.launch(args).await.expect_err(&text);
        assert!(!self.received().exists(), "{text}: the game was opened");
        let field = |name: &str| body[name].as_str().unwrap().to_owned();
        (field("error"), field("message"))
    }

    /// Opens the game and returns what reached it.
    async fn played(&self, args: Value) -> String {
        let game = self.launch(args).await.unwrap();
        let limit = std::time::Instant::now() + Duration::from_secs(30);
        while !self.received().exists() {
            assert!(std::time::Instant::now() < limit, "the game did not open");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let text = std::fs::read_to_string(self.received()).unwrap();
        std::fs::remove_file(self.received()).unwrap();
        let id = game["instance_id"].as_str().unwrap();
        while self.core().is_instance_running(id).await {
            assert!(std::time::Instant::now() < limit, "the game did not close");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        text
    }
}

/// With the offline account selected, the game opens with the Microsoft one that was asked for,
/// and the next one, without asking, with the selected one again.
#[tokio::test]
async fn the_game_gets_the_account_asked_for_and_the_selected_one_stays() {
    let e = Env::new(true).await;
    e.java(None).await;
    let steve = e.core().add_offline_account("Steve").await.unwrap();
    // Mojang changed the name: the saved one is corrected without selecting the account.
    let session = microsoft_session("NewName").await;
    e.microsoft("OldName", Some(&session)).await;

    let premium = format!("--username NewName --uuid {PREMIUM} --accessToken {TOKEN}");
    let args = e
        .played(json!({"instance": "fake", "account": "oldname"}))
        .await;
    assert!(args.contains(&premium), "{args}");
    assert_eq!(
        e.core().find_account(PREMIUM).await.unwrap().name,
        "NewName"
    );
    let args = e
        .played(json!({"edition": "java", "account_type": "microsoft"}))
        .await;
    assert!(args.contains(&premium), "{args}");

    let args = e.played(json!({"instance": "fake"})).await;
    let offline = format!("--username Steve --uuid {}", steve.id);
    assert!(args.contains(&offline), "{args}");
}

/// An offline and a Microsoft account with the same name are told apart by the type, and two
/// that only differ in upper and lower case, by how the name is written.
#[tokio::test]
async fn the_type_or_the_spelling_tell_two_accounts_apart() {
    let e = Env::new(true).await;
    e.java(None).await;
    let alex = e.core().add_offline_account("Alex").await.unwrap();
    let steve = e.core().add_offline_account("Steve").await.unwrap();
    let session = microsoft_session("Steve").await;
    e.microsoft("Steve", Some(&session)).await;

    let (error, message) = e
        .refused(json!({"instance": "fake", "account": "Steve"}))
        .await;
    assert_eq!(error, "invalid_input");
    for part in [
        r#""Alex" (offline), "Steve" (offline), "Steve" (microsoft)"#,
        "`account_type`",
        "select one in Shard",
    ] {
        assert!(message.contains(part), "{message}");
    }
    // Two offline ones: the type alone does not say which.
    let (error, _) = e
        .refused(json!({"instance": "fake", "account_type": "offline"}))
        .await;
    assert_eq!(error, "invalid_input");

    for (kind, id) in [("offline", steve.id.as_str()), ("microsoft", PREMIUM)] {
        let args = e
            .played(json!({"instance": "fake", "account": "steve", "account_type": kind}))
            .await;
        assert!(
            args.contains(&format!("--uuid {id}")),
            "{kind}: {args} ({})",
            alex.id
        );
    }

    let lower = e.core().add_offline_account("alex").await.unwrap();
    for (name, id) in [("Alex", &alex.id), ("alex", &lower.id)] {
        let args = e.played(json!({"instance": "fake", "account": name})).await;
        assert!(args.contains(&format!("--uuid {id}")), "{name}: {args}");
    }
    let (error, _) = e
        .refused(json!({"instance": "fake", "account": "ALEX"}))
        .await;
    assert_eq!(error, "invalid_input");
}

#[tokio::test]
async fn an_account_that_is_not_found_opens_nothing() {
    let e = Env::new(true).await;
    e.java(None).await;
    for args in [
        json!({"instance": "fake", "account": "Steve"}),
        json!({"instance": "fake", "account_type": "microsoft"}),
    ] {
        let (error, message) = e.refused(args).await;
        assert_eq!(error, "account_not_found");
        assert!(message.contains("no saved accounts"), "{message}");
    }

    let steve = e.core().add_offline_account("Steve").await.unwrap();
    let session = microsoft_session("Alex").await;
    e.microsoft("Alex", Some(&session)).await;
    for args in [
        json!({"instance": "fake", "account": "Herobrine"}),
        json!({"instance": "fake", "account": "Alex", "account_type": "offline"}),
        json!({"instance": "fake", "account_type": "shard"}),
        // Neither an id nor the start of one is a name.
        json!({"instance": "fake", "account": PREMIUM}),
        json!({"instance": "fake", "account": "11111111-2222-3333-4444-555555555555"}),
        json!({"instance": "fake", "account": &PREMIUM[..6]}),
        json!({"instance": "fake", "account": steve.id}),
    ] {
        let (error, message) = e.refused(args).await;
        assert_eq!(error, "account_not_found");
        assert!(
            message.contains(r#""Steve" (offline), "Alex" (microsoft)"#),
            "{message}"
        );
    }
    for empty in ["", "  "] {
        for args in [
            json!({"instance": "fake", "account": empty}),
            json!({"instance": "fake", "account": empty, "account_type": "microsoft"}),
        ] {
            assert_eq!(e.refused(args).await.0, "invalid_input");
        }
    }
}

/// The AI cannot sign in: it is told where the user does it, also for the selected account.
#[tokio::test]
async fn without_a_session_it_sends_the_user_to_the_app() {
    let e = Env::new(true).await;
    e.java(None).await;
    e.core().add_offline_account("Steve").await.unwrap();
    e.microsoft("Alex", None).await;
    let asked = json!({"instance": "fake", "account": "Alex"});
    let (error, message) = e.refused(asked.clone()).await;
    assert_eq!(error, "auth_refresh_token_missing");
    assert!(message.contains("Shard app"), "{message}");

    e.secrets.set("shard.sisu", PREMIUM, "{}").unwrap();
    let (error, message) = e.refused(asked).await;
    assert_eq!(error, "auth_session_expired");
    assert!(message.contains("Shard app"), "{message}");

    e.core().set_active_account(PREMIUM).await.unwrap();
    let (error, message) = e.refused(json!({"instance": "fake"})).await;
    assert_eq!(error, "auth_session_expired");
    assert!(message.contains("Shard app"), "{message}");
}

/// The session of a Shard account is renewed for this launch without selecting it, although the
/// launch fails later. When it cannot be renewed, the app does not sign in to those accounts.
#[tokio::test]
async fn a_shard_account_renews_its_session_without_being_selected() {
    let server = MockServer::start().await;
    let answer = |token: &str| {
        ResponseTemplate::new(200).set_body_json(json!({
            "accessToken": token, "clientToken": "CLIENT",
            "selectedProfile": {"id": PREMIUM, "name": "Alex"},
        }))
    };
    for (step, response) in [
        ("authenticate", answer("OLD_SESSION")),
        ("validate", ResponseTemplate::new(403)),
        ("refresh", ResponseTemplate::new(403)),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/authserver/{step}")))
            .respond_with(response)
            .with_priority(5)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/authserver/refresh"))
        .respond_with(answer("NEW_SESSION"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;

    let e = Env::new(false).await;
    // The client is not on the server: the launch goes past the session and no further.
    e.java(Some(&format!("{}/client.jar", server.uri()))).await;
    e.core()
        .update_settings(|s| s.yggdrasil_base_url = Some(server.uri()))
        .await
        .unwrap();
    e.core().add_offline_account("Steve").await.unwrap();
    let alex = e.core().add_shard_account("Alex", "x").await.unwrap();
    let args = json!({"instance": "fake", "account_type": "shard"});

    let (error, message) = e.refused(args.clone()).await;
    assert_eq!(error, "http_status", "{message}");
    let saved = e.secrets.get("shard.yggdrasil", &alex.id).unwrap().unwrap();
    assert!(saved.contains("NEW_SESSION"), "the session was not renewed");

    let (error, message) = e.refused(args).await;
    assert_eq!(error, "auth_session_expired");
    assert!(message.contains("`shard account add-shard`"), "{message}");
    assert!(!message.contains("Shard app"), "{message}");
}

/// The core names an account that is gone by its id.
#[test]
fn an_account_removed_meanwhile_is_told_without_its_id() {
    let gone = launch_failed(Error::AccountNotFound(PREMIUM.into()), None);
    let answer = serde_json::to_string(&fail(gone).unwrap()).unwrap();
    assert!(answer.contains("account_not_found"), "{answer}");
    assert!(!answer.contains(&PREMIUM[..8]), "{answer}");
}

/// Bedrock signs in with its own engine: the account is refused, not ignored.
#[tokio::test]
async fn bedrock_takes_no_account() {
    let e = Env::new(true).await;
    e.core().add_offline_account("Steve").await.unwrap();
    let new = NewInstance {
        name: "Rock".into(),
        game: GameVersion {
            mc: "latest".into(),
            loader: LoaderKind::Bedrock,
            loader_version: Some("windows_store".into()),
            extra: Default::default(),
        },
    };
    e.core().create_instance(new).await.unwrap();
    for (args, option) in [
        (json!({"instance": "rock", "account": "Steve"}), "`account`"),
        (
            json!({"edition": "bedrock", "account_type": "offline"}),
            "`account_type`",
        ),
    ] {
        let (error, message) = e.refused(args).await;
        assert_eq!(error, "invalid_input");
        assert!(
            message.contains("Bedrock") && message.contains(option),
            "{message}"
        );
    }
}

/// Horizon prepares and opens with the account asked for, and says that it only takes Microsoft
/// ones before it looks at the session or downloads anything.
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), target_os = "macos"))]
#[tokio::test]
async fn horizon_uses_the_microsoft_account_asked_for() {
    let e = Env::new(true).await;
    let build = e.dir.path().join("build");
    let ready = e.dir.path().join("ready");
    write(build.join("research-lock.json"), "{}");
    for (name, api, otherwise) in [
        (
            "horizon-client",
            include_str!("../../../tests/fixtures/horizon/client-launch-api.json"),
            format!(
                "cat > '{0}.part'; mv '{0}.part' '{0}'",
                e.received().display()
            ),
        ),
        (
            "horizon-prepare",
            include_str!("../../../tests/fixtures/horizon/prepare-launch-api.json"),
            format!("[ \"$1\" = --check ] && [ -f '{}' ]", ready.display()),
        ),
    ] {
        let text = format!(
            "#!/bin/sh\nif [ \"$1\" = --launch-api ]; then cat <<'EOF'\n{api}\nEOF\n\
             else {otherwise}\nfi\n"
        );
        script(&build.join(name), &text);
    }
    let tag = Some("mine".to_owned());
    let build = e
        .core()
        .import_horizon_build(&build, tag, false)
        .await
        .unwrap();
    e.core()
        .create_horizon_instance("Rust", &build.tag, false)
        .await
        .unwrap();
    e.core().add_offline_account("Steve").await.unwrap();
    let session = microsoft_session("Alex").await;
    e.microsoft("Alex", Some(&session)).await;
    // A Shard account without its session.
    let file = e.core().paths().accounts_file();
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["accounts"].as_array_mut().unwrap().push(json!({
        "id": "shard0123456789", "name": "Drasl", "kind": "shard", "skin_url": null,
        "added_at": 1, "last_used": null,
    }));
    write(&file, saved.to_string());

    for args in [
        json!({"instance": "rust"}),
        json!({"instance": "rust", "account": "Steve"}),
        json!({"instance": "rust", "account": "Drasl"}),
    ] {
        assert_eq!(e.refused(args).await.0, "microsoft_required");
    }
    // Not prepared yet: with the selected account it would ask for a Microsoft one here.
    let asked = json!({"instance": "rust", "account": "Alex"});
    let (error, message) = e.refused(asked.clone()).await;
    assert_ne!(error, "microsoft_required", "{message}");

    write(&ready, "");
    let session: Value = serde_json::from_str(&e.played(asked).await).unwrap();
    assert_eq!(session["uuid"], PREMIUM);
    assert_eq!(session["name"], "Alex");
}
