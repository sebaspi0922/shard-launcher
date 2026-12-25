//! The last step of a Microsoft sign-in saves two things, the session in the keyring and the
//! account in `accounts.json`: a session with no account could not be removed from Shard.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use minecraft_auth::msa::MsaToken;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::Options;
use crate::auth::Endpoints;
use crate::secrets::{MemoryStore, SecretStore};

const ID: &str = "11111111222233334444555555555555";

/// What is left when the person has already accepted on Microsoft's page: a session that needs
/// no network.
async fn signed_in() -> JavaAuthManager {
    let later = (now_secs() + 3600) * 1000;
    let mut json = JavaAuthManager::builder(reqwest::Client::new())
        .login_msa_token(MsaToken {
            expire_time_ms: later,
            access_token: "a".into(),
            refresh_token: Some("r".into()),
        })
        .to_json()
        .await
        .unwrap();
    json["minecraft_token"] =
        json!({"expire_time_ms": later, "token_type": "Bearer", "access_token": "m"});
    json["minecraft_profile"] = json!({"id": uuid::Uuid::parse_str(ID).unwrap(), "name": "Steve"});
    msa::from_saved_json(reqwest::Client::new(), &json.to_string()).unwrap()
}

async fn env(secrets: Arc<dyn SecretStore>) -> (tempfile::TempDir, MockServer, Core) {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/minecraft/profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": ID, "name": "Steve"})))
        .mount(&server)
        .await;
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_owned()),
        secrets: Some(secrets),
        endpoints: Endpoints::all(&server.uri()),
        ..Options::default()
    })
    .await
    .unwrap();
    (dir, server, core)
}

#[tokio::test]
async fn a_sign_in_that_cannot_be_saved_leaves_no_session() {
    let secrets = Arc::new(MemoryStore::default());
    let (_dir, _server, core) = env(secrets.clone()).await;
    std::fs::write(core.paths().accounts_file(), "{ broken").unwrap();

    let error = core.finish_msa(signed_in().await, None).await.unwrap_err();
    assert!(matches!(error, Error::Json { .. }), "{error:?}");
    assert!(
        secrets.get(&sisu_service(), ID).unwrap().is_none(),
        "a session with no account stays in the keyring"
    );
}

/// A keyring that asks for its password before saving.
#[derive(Debug, Default)]
struct Locked {
    inner: MemoryStore,
    asked: AtomicBool,
    unlocked: AtomicBool,
}

impl SecretStore for Locked {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        self.inner.get(service, user)
    }
    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        self.asked.store(true, SeqCst);
        while !self.unlocked.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.inner.set(service, user, secret)
    }
    fn delete(&self, service: &str, user: &str) -> Result<()> {
        self.inner.delete(service, user)
    }
}

/// The person presses Cancel in Shard while the keyring asks for its password, and then writes it.
/// Either the account is saved or its session is not: both or none.
#[tokio::test]
async fn a_sign_in_cancelled_while_saving_leaves_no_session_without_its_account() {
    let keyring = Arc::new(Locked::default());
    let (_dir, _server, core) = env(keyring.clone()).await;
    let manager = signed_in().await;
    let sign_in = tokio::spawn({
        let core = core.clone();
        async move { core.finish_msa(manager, None).await }
    });
    while !keyring.asked.load(SeqCst) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // What Cancel does (`cancel_login` in ui/src/accounts_backend.rs).
    sign_in.abort();
    let _ = sign_in.await;
    keyring.unlocked.store(true, SeqCst);

    // What is still being saved gets the time to end.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let session = keyring.inner.get(&sisu_service(), ID).unwrap().is_some();
    let account = core.accounts().await.unwrap().find(ID).is_some();
    assert_eq!(session, account, "(session in the keyring, account listed)");
}
