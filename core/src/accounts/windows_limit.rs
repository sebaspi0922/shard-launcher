//! A Microsoft session is several times longer than what an entry of the Windows Credential Manager
//! takes, and it has to be saved, read and deleted anyway.

use std::sync::Arc;

use minecraft_auth::msa::MsaToken;

use super::*;
use crate::Options;
use crate::secrets::SecretStore;
use crate::secrets::tests::{CredentialManager, split};

const ID: &str = "0123456789abcdef0123456789abcdef";

/// A whole session whose tokens have 400 characters: the real ones go from 400 to 2000.
async fn session() -> JavaAuthManager {
    let later = (now_secs() + 3600) * 1000;
    let token = |c: &str| c.repeat(400);
    let mut json = JavaAuthManager::builder(reqwest::Client::new())
        .login_msa_token(MsaToken {
            expire_time_ms: later,
            access_token: token("a"),
            refresh_token: Some(token("r")),
        })
        .to_json()
        .await
        .unwrap();
    json["xbl_device_token"] =
        serde_json::json!({"expire_time_ms": later, "token": token("d"), "device_id": "D"});
    json["xbl_sisu"] = serde_json::json!({
        "user_token": {"expire_time_ms": later, "token": token("u"), "user_hash": "1"},
        "title_token": {"expire_time_ms": later, "token": token("t"), "title_id": "2"},
        "xsts_token": {"expire_time_ms": later, "token": token("x"), "user_hash": "1"},
    });
    json["minecraft_token"] = serde_json::json!(
        {"expire_time_ms": later, "token_type": "Bearer", "access_token": token("m")}
    );
    msa::from_saved_json(reqwest::Client::new(), &json.to_string()).unwrap()
}

#[tokio::test]
async fn a_microsoft_session_fits_in_the_windows_keyring() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(split(CredentialManager::default()));
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_owned()),
        secrets: Some(store.clone()),
        ..Options::default()
    })
    .await
    .unwrap();
    let manager = session().await;
    let profile = Profile {
        id: ID.into(),
        name: "Steve".into(),
        skins: Vec::new(),
        capes: Vec::new(),
    };
    let saved = msa::to_saved_json(&manager).await.unwrap();
    let account = core.save_msa_sign_in(&profile, saved).await.unwrap();
    let (_, raw) = core.load_sisu_manager(&account).await.unwrap();
    assert_eq!(raw, msa::to_saved_json(&manager).await.unwrap());

    // Removing the account leaves nothing of it in the keyring.
    core.remove_account(ID).await.unwrap();
    assert_eq!(store.entries.count(), 0);
}

/// A keyring that takes its time, like the real one.
#[derive(Debug, Default)]
struct Slow(CredentialManager);

impl SecretStore for Slow {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        self.0.get(service, user)
    }

    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(2));
        self.0.set(service, user, secret)
    }

    fn delete(&self, service: &str, user: &str) -> Result<()> {
        self.0.delete(service, user)
    }
}

/// The app and the CLI renew the session at the same time.
#[tokio::test]
async fn two_shards_that_save_at_once_leave_a_whole_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(split(Slow::default()));
    let open = || {
        Core::open(Options {
            data_dir: Some(dir.path().to_owned()),
            secrets: Some(store.clone()),
            ..Options::default()
        })
    };
    let (app, cli) = (open().await.unwrap(), open().await.unwrap());
    let sessions = ["a".repeat(8000), "c".repeat(8000)];
    for round in 0..5 {
        let (a, c) = tokio::join!(
            app.secret_set(sisu_service(), ID.into(), sessions[0].clone()),
            cli.secret_set(sisu_service(), ID.into(), sessions[1].clone()),
        );
        a.unwrap();
        c.unwrap();
        let read = app.secret_get(sisu_service(), ID.into()).await.unwrap();
        assert!(read.is_some_and(|s| sessions.contains(&s)), "round {round}");
    }
}
