//! A token that Minecraft rejects is renewed from Microsoft on, with fake servers in the place of
//! Microsoft's, Xbox's and Minecraft's.

use std::sync::{Arc, Mutex};

use minecraft_auth::msa::MsaToken;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::Options;
use crate::auth::Endpoints;
use crate::auth::msa::tests::server_of;
use crate::secrets::{MemoryStore, SecretStore};

const ID: &str = "11111111222233334444555555555555";

/// A session whose tokens are all good, as this computer sees it.
async fn session() -> String {
    let later = (now_secs() + 3600) * 1000;
    let mut json = JavaAuthManager::builder(reqwest::Client::new())
        .login_msa_token(MsaToken {
            expire_time_ms: later,
            access_token: "MSA_1".into(),
            refresh_token: Some("REFRESH_1".into()),
        })
        .to_json()
        .await
        .unwrap();
    let token = |t: &str| json!({"expire_time_ms": later, "token": t, "user_hash": "h", "title_id": "t", "device_id": "d"});
    json["xbl_sisu"] = json!({
        "user_token": token("USER_1"), "title_token": token("TITLE_1"), "xsts_token": token("XSTS_1"),
    });
    json["minecraft_token"] =
        json!({"expire_time_ms": later, "token_type": "Bearer", "access_token": "MC_1"});
    json["minecraft_profile"] = json!({"id": uuid::Uuid::parse_str(ID).unwrap(), "name": "Old"});
    json.to_string()
}

#[tokio::test]
async fn a_token_that_minecraft_rejects_is_renewed_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemoryStore::default());
    let minecraft = MockServer::start().await;
    for (token, answer) in [
        ("Bearer MC_1", ResponseTemplate::new(401)),
        (
            "Bearer MC_2",
            ResponseTemplate::new(200).set_body_json(json!({"id": ID, "name": "New"})),
        ),
    ] {
        Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .and(header("authorization", token))
            .respond_with(answer)
            .expect(1)
            .mount(&minecraft)
            .await;
    }
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_owned()),
        secrets: Some(secrets.clone()),
        endpoints: Endpoints::all(&minecraft.uri()),
        ..Options::default()
    })
    .await
    .unwrap();

    // What each step sends of the one before.
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    let hosts = [
        "login.live.com",
        "device.auth.xboxlive.com",
        "sisu.xboxlive.com",
        "api.minecraftservices.com",
    ];
    core.http().set_client(server_of(&hosts, move |request, sent| {
        let token = |token: &str, claims: Value| json!({"NotAfter": "2126-01-01T00:00:00Z", "Token": token, "DisplayClaims": claims});
        let user = json!({"xui": [{"uhs": "h"}]});
        let (step, answer) = if request.contains("/oauth20_token.srf") {
            let answer = json!({"expires_in": 3600, "access_token": "MSA_2", "refresh_token": "REFRESH_2"});
            (sent.contains("refresh_token=REFRESH_1").then_some("microsoft"), answer)
        } else if request.contains("/device/authenticate") {
            (Some("device"), token("DEVICE", json!({"xdi": {"did": "d"}})))
        } else if request.contains("/authorize") {
            let answer = json!({
                "UserToken": token("USER_2", user.clone()),
                "TitleToken": token("TITLE_2", json!({"xti": {"tid": "t"}})),
                "AuthorizationToken": token("XSTS_2", user),
            });
            (sent.contains("MSA_2").then_some("xbox"), answer)
        } else if request.contains("/launcher/login") {
            let answer = json!({"expires_in": 3600, "token_type": "Bearer", "access_token": "MC_2"});
            (sent.contains("XSTS_2").then_some("minecraft"), answer)
        } else {
            // The page that the date is taken from.
            return Value::Null;
        };
        seen.lock().unwrap().push(step.unwrap_or("with an old token"));
        answer
    }));

    let accounts = json!({"schema": 1, "active": ID, "accounts": [
        {"id": ID, "name": "Old", "kind": "msa", "added_at": 0},
    ]});
    std::fs::write(core.paths().accounts_file(), accounts.to_string()).unwrap();
    secrets.set(&sisu_service(), ID, &session().await).unwrap();

    let account = core.refresh_account(ID).await.unwrap();
    assert_eq!(account.name, "New");
    let renewed = ["microsoft", "device", "xbox", "minecraft"];
    assert_eq!(*steps.lock().unwrap(), renewed);

    // The game opens with the new one, without renewing it again.
    let session = core.session(None).await.unwrap();
    assert_eq!(
        (session.access_token.expose(), &*session.name),
        ("MC_2", "New")
    );
    assert_eq!(*steps.lock().unwrap(), renewed);
    let saved = secrets.get(&sisu_service(), ID).unwrap().unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved["msa_token"]["refresh_token"], "REFRESH_2");
}
