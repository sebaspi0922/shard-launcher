//! Adapter for the official launcher's SISU flow through `minecraft-auth`.
//!
//! The crate waits with the device code inside `login_with_device_code_timeout`. The login runs in a
//! task to keep the two steps of Shard's API.

use std::sync::Arc;
use std::time::Duration;

use minecraft_auth::Error as SisuError;
use minecraft_auth::java::JavaAuthManager;
use minecraft_auth::msa::{MsaApplicationConfig, MsaDeviceCode, login_with_device_code_timeout};
use tokio::sync::{Mutex, oneshot};
use tokio::task::{AbortHandle, JoinHandle};

use super::{AuthError, xbox};
use crate::{Error, Result};

/// Code for the user to enter at `verification_uri`.
///
/// The associated task holds the `device_code` and it does not leave Rust. Dropping the
/// last copy of this value cancels the polling.
#[derive(Clone)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
    pub message: Option<String>,
    pending: Arc<PendingLogin>,
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceCode")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

struct PendingLogin {
    task: Mutex<Option<JoinHandle<Result<JavaAuthManager, SisuError>>>>,
    abort: AbortHandle,
}

impl PendingLogin {
    fn new(task: JoinHandle<Result<JavaAuthManager, SisuError>>) -> Self {
        Self {
            abort: task.abort_handle(),
            task: Mutex::new(Some(task)),
        }
    }

    async fn complete(&self) -> Result<JavaAuthManager> {
        let task = self
            .task
            .lock()
            .await
            .take()
            .ok_or_else(|| Error::InvalidInput("this sign-in code was already used".into()))?;
        match task.await {
            Ok(Ok(manager)) => Ok(manager),
            Ok(Err(error)) => Err(map_error(error)),
            Err(error) if error.is_cancelled() => Err(AuthError::DeviceCodeDeclined.into()),
            Err(error) => Err(AuthError::Unexpected {
                service: "Microsoft",
                detail: format!("the sign-in task failed: {error}"),
            }
            .into()),
        }
    }
}

impl Drop for PendingLogin {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

#[derive(Debug)]
struct DeviceCodeDetails {
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

impl From<&MsaDeviceCode> for DeviceCodeDetails {
    fn from(code: &MsaDeviceCode) -> Self {
        Self {
            user_code: code.user_code.clone(),
            verification_uri: code.verification_uri.clone(),
            expires_in: (code.expire_time_ms.saturating_sub(now_ms()).max(0) as u64).div_ceil(1000),
            interval: (code.interval_ms.max(0) as u64).div_ceil(1000),
        }
    }
}

/// Longer than any code lasts: the crate stops by itself when it expires, but without this limit it
/// would stop after 5 minutes of the 15 that Microsoft gives and the app shows.
const LOGIN_LIMIT: Duration = Duration::from_secs(3600);

/// Starts the login with the official launcher's Win32 application and device. Returns as
/// soon as Microsoft delivers the visible code.
pub async fn begin_login(client: reqwest::Client) -> Result<DeviceCode> {
    let (code_tx, code_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let token = login_with_device_code_timeout(
            &client,
            &MsaApplicationConfig::java_default(),
            |code| {
                let _ = code_tx.send(DeviceCodeDetails::from(code));
            },
            LOGIN_LIMIT,
        )
        .await?;
        Ok(JavaAuthManager::builder(client).login_msa_token(token))
    });
    let pending = Arc::new(PendingLogin::new(task));

    match code_rx.await {
        Ok(details) => Ok(DeviceCode {
            user_code: details.user_code,
            verification_uri: details.verification_uri,
            expires_in: details.expires_in,
            interval: details.interval,
            message: None,
            pending,
        }),
        // If no code arrived, the task ended: it returns its real error.
        Err(_) => match pending.complete().await {
            Ok(_) => Err(AuthError::Unexpected {
                service: "Microsoft",
                detail: "the sign-in ended without returning a code".into(),
            }
            .into()),
            Err(error) => Err(error),
        },
    }
}

pub(crate) async fn complete_login(code: &DeviceCode) -> Result<JavaAuthManager> {
    code.pending.complete().await
}

/// Restores a full session, including the device keys. A different configuration is not
/// reused: the tokens of another app are no good for SISU and the user must log in again.
pub fn from_saved_json(client: reqwest::Client, raw: &str) -> Result<JavaAuthManager> {
    let json: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| AuthError::SessionExpired)?;
    let official = MsaApplicationConfig::java_default();
    let config = json.get("application_config");
    let is_official = config
        .and_then(|c| c.get("client_id"))
        .and_then(serde_json::Value::as_str)
        == Some(official.client_id.as_str())
        && config
            .and_then(|c| c.get("scope"))
            .and_then(serde_json::Value::as_str)
            == Some(official.scope.as_str());
    if !is_official {
        return Err(AuthError::LegacyMsaSession.into());
    }
    JavaAuthManager::from_json(client, &json).map_err(|error| match error {
        SisuError::Json(_) | SisuError::InvalidState(_) => AuthError::SessionExpired.into(),
        other => map_error(other),
    })
}

/// Serializes tokens and device keys to save them in the keyring.
pub async fn to_saved_json(manager: &JavaAuthManager) -> Result<String> {
    let json = manager.to_json().await.map_err(map_error)?;
    serde_json::to_string(&json).map_err(|e| Error::json("SISU session", e))
}

pub(crate) fn map_error(error: SisuError) -> Error {
    match error {
        SisuError::Http(error) => Error::Network(error),
        SisuError::Json(error) => AuthError::Unexpected {
            service: "Microsoft",
            detail: error.to_string(),
        }
        .into(),
        SisuError::Msa {
            error,
            error_description,
            ..
        } => match error.as_str() {
            "authorization_declined" | "access_denied" => AuthError::DeviceCodeDeclined.into(),
            "expired_token" | "code_expired" => AuthError::DeviceCodeExpired.into(),
            "invalid_grant" => AuthError::SessionExpired.into(),
            _ => AuthError::Msa {
                code: error,
                description: first_line(&error_description),
            }
            .into(),
        },
        SisuError::Xbl { error_code, .. } => AuthError::Xbox {
            xerr: error_code,
            message: xbox::xerr_message(error_code).into(),
        }
        .into(),
        SisuError::MinecraftServices { status, .. }
            if status == reqwest::StatusCode::UNAUTHORIZED =>
        {
            AuthError::SessionExpired.into()
        }
        SisuError::MinecraftServices {
            status,
            error,
            error_message,
        } => AuthError::Unexpected {
            service: "Minecraft",
            detail: format!("HTTP {status}: {error}: {}", first_line(&error_message)),
        }
        .into(),
        SisuError::ProfileNotFound => AuthError::NoProfile.into(),
        SisuError::UnexpectedResponse { endpoint, reason } => AuthError::Unexpected {
            service: endpoint,
            detail: reason,
        }
        .into(),
        SisuError::DeviceCodeTimedOut => AuthError::DeviceCodeExpired.into(),
        SisuError::Cancelled => AuthError::DeviceCodeDeclined.into(),
        SisuError::Webview(detail) => AuthError::Unexpected {
            service: "Microsoft",
            detail,
        }
        .into(),
        SisuError::InvalidState(_) => AuthError::SessionExpired.into(),
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or_default().trim().to_owned()
}

fn now_ms() -> i64 {
    crate::fsutil::now_secs().saturating_mul(1000)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use base64::prelude::*;
    use minecraft_auth::msa::MsaToken;
    use reqwest::StatusCode;
    use rustls::pki_types::PrivatePkcs8KeyDer;

    use super::*;

    fn manager() -> JavaAuthManager {
        JavaAuthManager::builder(reqwest::Client::new()).login_msa_token(MsaToken {
            expire_time_ms: now_ms() + 60_000,
            access_token: "ACCESS_DE_PRUEBA".into(),
            refresh_token: Some("REFRESH_DE_PRUEBA".into()),
        })
    }

    #[tokio::test]
    async fn sesion_serializada_conserva_configuracion_tokens_y_claves() {
        let json = to_saved_json(&manager()).await.unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["_save_version"], 1);
        assert_eq!(
            value["application_config"]["client_id"],
            MsaApplicationConfig::java_default().client_id
        );
        assert_eq!(value["device_type"], "Win32");
        assert_eq!(value["msa_token"]["refresh_token"], "REFRESH_DE_PRUEBA");
        assert!(value.get("device_key_pair").is_some());
        assert!(value.get("device_id").is_some());

        let restored = from_saved_json(reqwest::Client::new(), &json).unwrap();
        let roundtrip = to_saved_json(&restored).await.unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap(),
            serde_json::from_str::<serde_json::Value>(&roundtrip).unwrap()
        );
    }

    #[tokio::test]
    async fn sesion_de_otra_app_o_invalida_pide_relogin() {
        let mut value = manager().to_json().await.unwrap();
        value["application_config"]["client_id"] =
            serde_json::Value::String("00000000-0000-0000-0000-000000000001".into());
        let error = from_saved_json(reqwest::Client::new(), &value.to_string())
            .err()
            .expect("una app distinta debe pedir re-login");
        assert!(matches!(error, Error::Auth(AuthError::LegacyMsaSession)));
        assert_eq!(error.kind(), "auth_session_expired");

        let error = from_saved_json(reqwest::Client::new(), "not json")
            .err()
            .expect("JSON inválido debe pedir re-login");
        assert!(matches!(error, Error::Auth(AuthError::SessionExpired)));
    }

    #[test]
    fn errores_sisu_conservan_la_accion_esperada() {
        let cases = [
            (SisuError::DeviceCodeTimedOut, "auth_device_code_expired"),
            (SisuError::Cancelled, "auth_declined"),
            (
                SisuError::Msa {
                    status: StatusCode::BAD_REQUEST,
                    error: "invalid_grant".into(),
                    error_description: "revoked".into(),
                },
                "auth_session_expired",
            ),
            (
                SisuError::Msa {
                    status: StatusCode::BAD_REQUEST,
                    error: "authorization_declined".into(),
                    error_description: "declined".into(),
                },
                "auth_declined",
            ),
            (SisuError::ProfileNotFound, "auth_no_profile"),
            (
                SisuError::Xbl {
                    status: StatusCode::UNAUTHORIZED,
                    error_code: 2_148_916_233,
                    name: "XboxLive".into(),
                    message: "no profile".into(),
                },
                "auth_xbox",
            ),
        ];
        for (error, kind) in cases {
            assert_eq!(map_error(error).kind(), kind);
        }
    }

    /// Self-signed certificate and its key, only for these tests.
    const TEST_CERT: &str = "MIIBiTCCAS+gAwIBAgIUcGL45fzbG/XrTwATbuSD64Vev8owCgYIKoZIzj0EAwIwGTEXMBUGA1UEAwwObG9naW4ubGl2ZS5jb20wIBcNMjYxMjI1MDQ0MzEyWhgPMjEyNjEyMDEwNDQzMTJaMBkxFzAVBgNVBAMMDmxvZ2luLmxpdmUuY29tMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEyZHRtC2veXnFcFNylHUbVfHlrtv0GBdTKUVfZEzUtREYlrlRS3ZdAtd33a4A5snBLxd1/VAXWnx0wVLCBq6laaNTMFEwHQYDVR0OBBYEFB2HXdGxtDcNOpvYrxbutqkZMGFCMB8GA1UdIwQYMBaAFB2HXdGxtDcNOpvYrxbutqkZMGFCMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAwRQIhANbMfK0aQlyRizkJAj5eHJa95CnrC0w9ieCsFBPgDVKCAiB9A5DCfQDpCb9xn1QqNkOzgjs5bORcT/k/DatzrDVLGg==";
    const TEST_KEY: &str = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg5YCr++Ks0BtTB/sZ1QQh6MmpMehjCdqbsM5haoIWkh+hRANCAATJkdG0La95ecVwU3KUdRtV8eWu2/QYF1MpRV9kTNS1ERiWuVFLdl0C13fdrgDmycEvF3X9UBdafHTBUsIGrqVp";

    /// A server in the place of `hosts`, and a client that goes to it. `answer` gets the first line
    /// of the request and its body.
    pub(crate) fn server_of(
        hosts: &[&str],
        answer: impl Fn(&str, &str) -> serde_json::Value + Send + 'static,
    ) -> reqwest::Client {
        let der = |text: &str| BASE64_STANDARD.decode(text).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![der(TEST_CERT).into()],
                PrivatePkcs8KeyDer::from(der(TEST_KEY)).into(),
            )
            .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = reqwest::Client::builder()
            .no_proxy()
            .tls_danger_accept_invalid_certs(true);
        for host in hosts {
            client = client.resolve(host, listener.local_addr().unwrap());
        }
        std::thread::spawn(move || {
            for tcp in listener.incoming() {
                let tls = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut stream = BufReader::new(rustls::StreamOwned::new(tls, tcp.unwrap()));
                let (mut request, mut line, mut length) = (String::new(), String::new(), 0);
                stream.read_line(&mut request).unwrap();
                while line != "\r\n" {
                    line.clear();
                    stream.read_line(&mut line).unwrap();
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut sent = vec![0; length];
                stream.read_exact(&mut sent).unwrap();
                let body = answer(&request, &String::from_utf8_lossy(&sent)).to_string();
                let stream = stream.get_mut();
                let head = "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length:";
                write!(stream, "{head} {}\r\n\r\n{body}", body.len()).unwrap();
                stream.conn.send_close_notify();
                stream.flush().unwrap();
            }
        });
        client.build().unwrap()
    }

    /// `login.live.com`: gives a code that lasts `expires_in` seconds, and the token at the
    /// second time it is asked. Returns a client that goes to it and how many times it was asked.
    fn microsoft(expires_in: u64) -> (reqwest::Client, Arc<AtomicUsize>) {
        let polls = Arc::new(AtomicUsize::new(0));
        let asked = polls.clone();
        let client = server_of(&["login.live.com"], move |request, _| {
            if request.contains("oauth20_connect") {
                serde_json::json!({
                    "expires_in": expires_in, "interval": 5, "device_code": "d",
                    "user_code": "ABCD-EFGH", "verification_uri": "https://microsoft.com/link",
                })
            } else if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                serde_json::json!({
                    "error": "authorization_pending", "error_description": "not yet",
                })
            } else {
                serde_json::json!({
                    "expires_in": 3600, "access_token": "a", "refresh_token": "r",
                })
            }
        });
        (client, polls)
    }

    /// Microsoft gives 15 minutes for the code, and the app shows them.
    #[tokio::test]
    async fn the_sign_in_waits_as_long_as_the_code_lasts() {
        let (client, polls) = microsoft(900);
        let code = begin_login(client).await.unwrap();
        while polls.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The answer to the first question arrives, and the next one waits 5 seconds.
        tokio::time::sleep(Duration::from_millis(500)).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(360)).await;
        tokio::time::resume();
        assert!(code.expires_in > 840, "{code:?}");
        let error = complete_login(&code).await.err().map(|e| e.kind());
        assert_eq!(error, None, "after 6 minutes of {} s", code.expires_in);
    }
}
