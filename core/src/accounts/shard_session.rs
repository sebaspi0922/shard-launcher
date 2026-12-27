//! The renewal of a Shard account's session: the server changes the token and the old one is no
//! longer valid, so the new one has to be saved once and by whoever renews.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::Options;
use crate::secrets::{MemoryStore, SecretStore};

const DELAY: Duration = Duration::from_millis(300);

/// The server's side of one session: only the last token given can be renewed, as Yggdrasil says.
struct Session {
    token: String,
    expired: bool,
    renewed: u32,
    sign_ins: u32,
}

#[derive(Clone)]
struct Yggdrasil(Arc<Mutex<Session>>);

fn body(token: &str) -> serde_json::Value {
    json!({
        "accessToken": token,
        "clientToken": "SHARD_CLIENT",
        "selectedProfile": {"id": "11111111222233334444555555555555", "name": "Steve"},
    })
}

impl Respond for Yggdrasil {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut s = self.0.lock().unwrap();
        let sent = serde_json::from_slice::<serde_json::Value>(&request.body)
            .ok()
            .and_then(|b| b["accessToken"].as_str().map(str::to_owned));
        let current = sent.as_deref() == Some(s.token.as_str());
        match request.url.path() {
            "/authserver/authenticate" => {
                s.sign_ins += 1;
                s.token = format!("S{}", s.sign_ins);
                ResponseTemplate::new(200).set_body_json(body(&s.token))
            }
            "/authserver/validate" if current && !s.expired => ResponseTemplate::new(204),
            "/authserver/refresh" if current => {
                s.renewed += 1;
                s.token = format!("T{}", s.renewed);
                s.expired = false;
                ResponseTemplate::new(200)
                    .set_body_json(body(&s.token))
                    .set_delay(DELAY)
            }
            _ => ResponseTemplate::new(403),
        }
    }
}

struct Env {
    _dir: tempfile::TempDir,
    _server: MockServer,
    state: Arc<Mutex<Session>>,
    secrets: Arc<MemoryStore>,
    /// Two Shard processes with the same data folder and the same keyring.
    app: Core,
    cli: Core,
    id: String,
}

/// An account whose token has just expired.
async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let state = Arc::new(Mutex::new(Session {
        token: String::new(),
        expired: true,
        renewed: 0,
        sign_ins: 0,
    }));
    for step in ["authenticate", "validate", "refresh"] {
        Mock::given(method("POST"))
            .and(path(format!("/authserver/{step}")))
            .respond_with(Yggdrasil(state.clone()))
            .mount(&server)
            .await;
    }
    let secrets = Arc::new(MemoryStore::default());
    let open = async || {
        Core::open(Options {
            data_dir: Some(dir.path().to_owned()),
            secrets: Some(secrets.clone()),
            ..Options::default()
        })
        .await
        .unwrap()
    };
    let (app, cli) = (open().await, open().await);
    app.update_settings(|s| s.yggdrasil_base_url = Some(server.uri()))
        .await
        .unwrap();
    let id = app.add_shard_account("Steve", "x").await.unwrap().id;
    Env {
        _dir: dir,
        _server: server,
        state,
        secrets,
        app,
        cli,
        id,
    }
}

async fn wait_for_the_renewal(state: &Mutex<Session>) {
    while state.lock().unwrap().renewed == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Two games opened at once with the same account: both get in.
#[tokio::test]
async fn two_that_renew_at_once_get_the_same_session() {
    let e = env().await;
    let (a, b) = tokio::join!(e.app.session(Some(&e.id)), e.app.session(Some(&e.id)));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.access_token, b.access_token);
}

/// The same with the app and the CLI.
#[tokio::test]
async fn two_processes_that_renew_at_once_get_the_same_session() {
    let e = env().await;
    let (a, b) = tokio::join!(e.app.session(Some(&e.id)), e.cli.session(Some(&e.id)));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.access_token, b.access_token);
}

/// A launch that is cancelled while the server renews the token does not lose the account.
#[tokio::test]
async fn a_cancelled_renewal_does_not_lose_the_account() {
    let e = env().await;
    tokio::select! {
        // First: on a slow machine both can be ready at once.
        biased;
        () = wait_for_the_renewal(&e.state) => {}
        r = e.app.session(Some(&e.id)) => panic!("{r:?}"),
    }
    e.app.session(Some(&e.id)).await.unwrap();
}

/// An account that is removed while its session is renewed leaves no secret in the keyring.
#[tokio::test]
async fn removing_an_account_that_is_being_renewed_leaves_no_secret() {
    let e = env().await;
    let remove = async {
        wait_for_the_renewal(&e.state).await;
        e.app.remove_account(&e.id).await.unwrap();
    };
    let (_, ()) = tokio::join!(e.app.session(Some(&e.id)), remove);
    assert!(e.app.accounts().await.unwrap().accounts.is_empty());
    assert_eq!(e.secrets.get(&shard_service(), &e.id).unwrap(), None);
}

/// Signing in again while the session is renewed: the token of the renewal, which is no longer
/// valid, does not replace the new one.
#[tokio::test]
async fn a_renewal_does_not_replace_a_new_sign_in() {
    let e = env().await;
    let sign_in = async {
        wait_for_the_renewal(&e.state).await;
        e.app.add_shard_account("Steve", "x").await.unwrap();
    };
    let (_, ()) = tokio::join!(e.app.session(Some(&e.id)), sign_in);
    let session = e.app.session(Some(&e.id)).await.unwrap();
    assert_eq!(session.access_token, Secret::new("S2"));
}
