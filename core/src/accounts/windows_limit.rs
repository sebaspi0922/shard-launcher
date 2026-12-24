//! A Microsoft session is several times longer than what an entry of the Windows Credential Manager
//! takes, and it has to be saved, read and deleted anyway.

use std::sync::Arc;

use minecraft_auth::msa::MsaToken;

use super::*;
use crate::Options;
use crate::secrets::tests::CredentialManager;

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
    let store = Arc::new(CredentialManager::default());
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_owned()),
        secrets: Some(store.clone()),
        ..Options::default()
    })
    .await
    .unwrap();
    let manager = session().await;
    core.store_sisu_session(ID, &manager).await.unwrap();

    let profile = Profile {
        id: ID.into(),
        name: "Steve".into(),
        skins: Vec::new(),
        capes: Vec::new(),
    };
    let account = core.upsert_msa_account(&profile).await.unwrap();
    let (_, raw) = core.load_sisu_manager(&account).await.unwrap();
    assert_eq!(raw, msa::to_saved_json(&manager).await.unwrap());

    // Removing the account leaves nothing of it in the keyring.
    core.remove_account(ID).await.unwrap();
    assert_eq!(store.count(), 0);
}
