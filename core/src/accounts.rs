//! Account management: `accounts.json` (public data) + secrets in the keyring.
//!
//! Secrets per Microsoft account (user = account UUID):
//! - `<APP_ID>.sisu`: full SISU session, including tokens and device keys.
//! - `<APP_ID>.msa` and `<APP_ID>.mc`: old format; they are only read to ask for a new
//!   login and are deleted when the account is removed.

use std::path::Path;
use std::time::Duration;

use minecraft_auth::java::{JavaAuthManager, JavaLaunchSession};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::mc::{self, Profile, SkinVariant};
use crate::auth::msa::{self, DeviceCode};
use crate::auth::{Account, AccountKind, AuthError, Session, UserType, offline, yggdrasil};
use crate::events::Event;
use crate::file_lock::take_turn;
use crate::fsutil::{now_secs, read_json, write_json};
use crate::launcher::Core;
use crate::paths::APP_ID;
use crate::secrets::Secret;
use crate::settings::DEFAULT_YGGDRASIL_BASE_URL;
use crate::{Error, Result};

const ACCOUNTS_SCHEMA: u32 = 1;
/// How long a session waits for another one of the same account to be renewed. After this, the
/// server does not answer it or its process is stopped.
const RENEWAL_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountsFile {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// Top-level fields that this version does not know (written by a newer Shard); they are kept
    /// as they are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl AccountsFile {
    pub fn find(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn active_account(&self) -> Option<&Account> {
        self.active.as_deref().and_then(|id| self.find(id))
    }
}

/// The accounts with this name, in any case. `Steve` and `steve` are two offline accounts: how it
/// is written tells them apart.
pub fn by_name<'a>(
    accounts: impl IntoIterator<Item = &'a Account>,
    name: &str,
) -> Vec<&'a Account> {
    let mut named: Vec<_> = accounts
        .into_iter()
        .filter(|a| a.name.eq_ignore_ascii_case(name))
        .collect();
    if named.iter().filter(|a| a.name == name).count() == 1 {
        named.retain(|a| a.name == name);
    }
    named
}

fn msa_service() -> String {
    format!("{APP_ID}.msa")
}

fn mc_service() -> String {
    format!("{APP_ID}.mc")
}

fn sisu_service() -> String {
    format!("{APP_ID}.sisu")
}

fn shard_service() -> String {
    format!("{APP_ID}.yggdrasil")
}

#[derive(Serialize, Deserialize)]
struct ShardLogin {
    base: String,
    credentials: yggdrasil::Credentials,
}

fn ensure_expected_account(launch: &JavaLaunchSession, expected_id: Option<&str>) -> Result<()> {
    if let Some(expected) = expected_id
        && expected != launch.player_uuid.simple().to_string()
    {
        return Err(AuthError::Unexpected {
            service: "Minecraft",
            detail: format!(
                "the session belongs to another account ({})",
                launch.player_name
            ),
        }
        .into());
    }
    Ok(())
}

fn set_profile(file: &mut AccountsFile, profile: &Profile) -> Result<Account> {
    let account = file
        .accounts
        .iter_mut()
        .find(|a| a.id == profile.id)
        .ok_or_else(|| Error::AccountNotFound(profile.id.clone()))?;
    account.name = profile.name.clone();
    account.skin_url = profile.active_skin().map(|s| s.url.clone());
    let account = account.clone();
    file.active.get_or_insert_with(|| account.id.clone());
    Ok(account)
}

impl Core {
    pub async fn accounts(&self) -> Result<AccountsFile> {
        Ok(read_json(&self.paths().accounts_file())
            .await?
            .unwrap_or_default())
    }

    /// Looks up by exact local identifier, name or identifier prefix. The exact id wins
    /// over the name: the Shard server sets the names and one may match another account's id.
    pub async fn find_account(&self, query: &str) -> Result<Account> {
        // An empty `AccountNotFound` means that none was asked for and none is selected.
        if query.trim().is_empty() {
            return Err(Error::InvalidInput("the account cannot be empty".into()));
        }
        let file = self.accounts().await?;
        if let Some(a) = file.find(query) {
            return Ok(a.clone());
        }
        let q = query.replace('-', "").to_lowercase();
        match by_name(&file.accounts, query).as_slice() {
            [one] => return Ok((*one).clone()),
            [] => {}
            several => {
                let ids: Vec<_> = several.iter().map(|a| a.id.as_str()).collect();
                return Err(Error::InvalidInput(format!(
                    "there are several accounts named {query}; use the id of one: {}",
                    ids.join(", ")
                )));
            }
        }
        let by_id: Vec<_> = file
            .accounts
            .iter()
            .filter(|a| !q.is_empty() && a.id.starts_with(&q))
            .collect();
        match by_id.as_slice() {
            [one] => Ok((*one).clone()),
            _ => Err(Error::AccountNotFound(query.to_owned())),
        }
    }

    async fn update_accounts<T>(
        &self,
        f: impl FnOnce(&mut AccountsFile) -> Result<T>,
    ) -> Result<T> {
        let _guard = self.inner.accounts_lock.lock().await;
        let _turn = self.save_turn("accounts").await;
        let mut file = self.accounts().await?;
        let out = f(&mut file)?;
        self.save_accounts(file).await?;
        Ok(out)
    }

    async fn save_accounts(&self, mut file: AccountsFile) -> Result<()> {
        // A file from a newer version keeps its `schema`: lowering it would make it pass for one of
        // this version. The write is not refused: it is saved with the known fields and the unknown
        // ones as they are.
        file.schema = file.schema.max(ACCOUNTS_SCHEMA);
        write_json(&self.paths().accounts_file(), &file).await?;
        self.inner.events.emit(Event::AccountsChanged);
        Ok(())
    }

    /// Step 1 of the SISU login: returns the code and leaves the polling in a task that is
    /// cancelled when `DeviceCode` is dropped.
    pub async fn begin_msa_login(&self) -> Result<DeviceCode> {
        // Without a keyring the account could not be saved at the end: it is told before the person
        // goes to Microsoft's page. With `--offline` nobody goes there, and that is what is told.
        if !self.http().is_offline() {
            self.secret_get(sisu_service(), "sign-in".into()).await?;
        }
        msa::begin_login(self.http().client()?.clone())
            .await
            .map_err(|e| self.http().offline_error(e))
    }

    /// Step 2: waits for the user, completes the chain and saves the account.
    pub async fn complete_msa_login(&self, code: &DeviceCode) -> Result<Account> {
        let manager = msa::complete_login(code)
            .await
            .map_err(|e| self.http().offline_error(e))?;
        self.finish_msa(manager, None).await
    }

    /// Completes the profile and saves the whole session, including the SISU keys.
    async fn finish_msa(
        &self,
        manager: JavaAuthManager,
        expected_id: Option<&str>,
    ) -> Result<Account> {
        let launch = match manager.launch_session().await {
            Ok(launch) => launch,
            Err(minecraft_auth::Error::ProfileNotFound) => {
                let entitlements = manager
                    .entitlements()
                    .await
                    .map_err(|e| self.http().offline_error(msa::map_error(e)))?;
                return Err(if entitlements.items.is_empty() {
                    AuthError::NotEntitled
                } else {
                    AuthError::NoProfile
                }
                .into());
            }
            Err(error) => return Err(self.http().offline_error(msa::map_error(error))),
        };
        ensure_expected_account(&launch, expected_id)?;

        // The crate's profile does not include skins; this call keeps that data in `accounts.json`
        // without redoing any authentication phase.
        let token = Secret::new(launch.access_token);
        let profile = mc::profile(self.http(), &self.inner.endpoints, &token)
            .await?
            .ok_or(AuthError::NoProfile)?;
        let session = msa::to_saved_json(&manager).await?;
        // On its own task: a sign-in cancelled here does not leave one saved without the other.
        let core = self.clone();
        tokio::spawn(async move { core.save_msa_sign_in(&profile, session).await })
            .await
            .map_err(|e| Error::Secrets(format!("task interrupted: {e}")))?
    }

    /// Adds the account, or updates the one there is, with its new session.
    async fn save_msa_sign_in(&self, profile: &Profile, session: String) -> Result<Account> {
        let _guard = self.inner.accounts_lock.lock().await;
        let _turn = self.save_turn("accounts").await;
        let mut file = self.accounts().await?;
        if file.find(&profile.id).is_none() {
            file.accounts.push(Account {
                id: profile.id.clone(),
                name: profile.name.clone(),
                kind: AccountKind::Msa,
                skin_url: None,
                added_at: now_secs(),
                last_used: None,
                extra: Default::default(),
            });
        }
        let account = set_profile(&mut file, profile)?;
        self.save_with_secret(file, sisu_service(), &account.id, session)
            .await?;
        Ok(account)
    }

    /// Saves the secret of an account and the list with it: both or none. The caller has the
    /// turn of the accounts.
    async fn save_with_secret(
        &self,
        file: AccountsFile,
        service: String,
        id: &str,
        secret: String,
    ) -> Result<()> {
        let id = id.to_owned();
        let previous = self.secret_get(service.clone(), id.clone()).await?;
        self.secret_set(service.clone(), id.clone(), secret).await?;
        if let Err(error) = self.save_accounts(file).await {
            match previous {
                Some(secret) => self.secret_set(service, id, secret).await?,
                None => self.secret_delete(service, id).await?,
            }
            return Err(error);
        }
        Ok(())
    }

    /// The saved SISU session and its text exactly as it is in the keychain.
    async fn load_sisu_manager(&self, account: &Account) -> Result<(JavaAuthManager, String)> {
        if let Some(raw) = self.secret_get(sisu_service(), account.id.clone()).await? {
            let manager = msa::from_saved_json(self.http().client()?.clone(), &raw)?;
            return Ok((manager, raw));
        }

        Err(AuthError::RefreshTokenMissing.into())
    }

    /// Uses the crate's lazy refresh and saves to the keychain only what changed: with a valid
    /// session there is nothing to write, and each write is a call to D-Bus or to the
    /// Credential Manager.
    async fn stored_msa_launch(&self, account: &Account) -> Result<JavaLaunchSession> {
        let (manager, raw) = self.load_sisu_manager(account).await?;
        let launch = manager
            .launch_session()
            .await
            .map_err(|e| self.http().offline_error(msa::map_error(e)))?;
        ensure_expected_account(&launch, Some(&account.id))?;
        let json = msa::to_saved_json(&manager).await?;
        if json != raw {
            let _guard = self.inner.accounts_lock.lock().await;
            let _turn = self.save_turn("accounts").await;
            // Meanwhile the account may have been removed, or signed in again.
            let id = account.id.clone();
            if self.secret_get(sisu_service(), id.clone()).await? == Some(raw) {
                self.secret_set(sisu_service(), id, json).await?;
            }
        }
        Ok(launch)
    }

    /// Changes the saved session of a Microsoft account, if it has one.
    async fn edit_session(&self, id: &str, f: impl FnOnce(&mut serde_json::Value)) -> Result<()> {
        let _guard = self.inner.accounts_lock.lock().await;
        let _turn = self.save_turn("accounts").await;
        let Some(raw) = self.secret_get(sisu_service(), id.to_owned()).await? else {
            return Ok(());
        };
        // One that cannot be read is told when it is used.
        let Ok(mut session) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Ok(());
        };
        let before = session.clone();
        f(&mut session);
        if session == before {
            return Ok(());
        }
        self.secret_set(sisu_service(), id.to_owned(), session.to_string())
            .await
    }

    /// The profile that Minecraft has now. The clock of this computer may say that a token which
    /// Minecraft already rejects is still good: then it is renewed, once.
    async fn current_profile(&self, account: &Account) -> Result<Profile> {
        let ask = async || {
            let launch = self.stored_msa_launch(account).await?;
            let token = Secret::new(launch.access_token);
            mc::profile(self.http(), &self.inner.endpoints, &token).await
        };
        let profile = match ask().await {
            Err(Error::HttpStatus { status: 401, .. }) => {
                self.edit_session(&account.id, |session| {
                    session["minecraft_token"] = serde_json::Value::Null;
                    session["xbl_sisu"] = serde_json::Value::Null;
                    session["msa_token"]["expire_time_ms"] = 0.into();
                })
                .await?;
                ask().await
            }
            other => other,
        };
        profile?.ok_or_else(|| AuthError::NoProfile.into())
    }

    /// What Minecraft says now of an account that is still in the list: only a sign-in adds one.
    async fn update_msa_account(&self, profile: &Profile) -> Result<Account> {
        // The crate never asks again for the profile that it saved with the session, and the game
        // opens with the name in it.
        self.edit_session(&profile.id, |session| {
            if let Some(name) = session.pointer_mut("/minecraft_profile/name") {
                *name = profile.name.clone().into();
            }
        })
        .await?;
        self.update_accounts(|file| set_profile(file, profile))
            .await
    }

    pub async fn add_offline_account(&self, name: &str) -> Result<Account> {
        offline::validate_name(name)?;
        let id = offline::offline_uuid(name).simple().to_string();
        self.update_accounts(|file| {
            if file.find(&id).is_some() {
                return Err(Error::AlreadyExists(format!(
                    "offline account {name} already exists"
                )));
            }
            let account = Account {
                id: id.clone(),
                name: name.to_owned(),
                kind: AccountKind::Offline,
                skin_url: None,
                added_at: now_secs(),
                last_used: None,
                extra: Default::default(),
            };
            file.accounts.push(account.clone());
            if file.active.is_none() {
                file.active = Some(id.clone());
            }
            Ok(account)
        })
        .await
    }

    pub async fn add_shard_account(&self, username: &str, password: &str) -> Result<Account> {
        let settings = self.settings().await;
        let base = yggdrasil::normalize_base(
            settings
                .yggdrasil_base_url
                .as_deref()
                .unwrap_or(DEFAULT_YGGDRASIL_BASE_URL),
        )?;
        let credentials = yggdrasil::authenticate(self.http(), &base, username, password).await?;
        let profile = &credentials.selected_profile;
        // An offline UUID may also exist on Drasl or on another Yggdrasil server.
        let digest = Sha256::digest(format!("{base}:{}", profile.id.simple()).as_bytes());
        let id = format!("shard{}", hex::encode(digest));
        let name = profile.name.clone();
        let login = ShardLogin { base, credentials };
        let json = serde_json::to_string(&login).map_err(|e| Error::json("Shard session", e))?;

        let _guard = self.inner.accounts_lock.lock().await;
        let _turn = self.save_turn("accounts").await;
        let mut file = self.accounts().await?;
        let existing = file.accounts.iter_mut().find(|a| a.id == id);
        let account = if let Some(account) = existing {
            account.name = name;
            account.clone()
        } else {
            let account = Account {
                id: id.clone(),
                name,
                kind: AccountKind::Shard,
                skin_url: None,
                added_at: now_secs(),
                last_used: None,
                extra: Default::default(),
            };
            file.accounts.push(account.clone());
            account
        };
        if file.active.is_none() {
            file.active = Some(id.clone());
        }

        self.save_with_secret(file, shard_service(), &id, json)
            .await?;
        Ok(account)
    }

    pub async fn set_active_account(&self, id: &str) -> Result<()> {
        self.update_accounts(|file| {
            if file.find(id).is_none() {
                return Err(Error::AccountNotFound(id.to_owned()));
            }
            file.active = Some(id.to_owned());
            Ok(())
        })
        .await
    }

    /// Deletes the secrets and removes the account. If the keyring fails, the account stays in
    /// the list so that it can be retried.
    pub async fn remove_account(&self, id: &str) -> Result<Account> {
        let _guard = self.inner.accounts_lock.lock().await;
        let _turn = self.save_turn("accounts").await;
        let mut file = self.accounts().await?;
        let pos = file
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or_else(|| Error::AccountNotFound(id.to_owned()))?;
        let account = file.accounts.remove(pos);
        match account.kind {
            AccountKind::Msa => {
                let a = self.secret_delete(msa_service(), account.id.clone()).await;
                let b = self.secret_delete(mc_service(), account.id.clone()).await;
                let c = self.secret_delete(sisu_service(), account.id.clone()).await;
                a.and(b).and(c)?;
            }
            AccountKind::Shard => {
                self.secret_delete(shard_service(), account.id.clone())
                    .await?
            }
            AccountKind::Offline => {}
        }
        if file.active.as_deref() == Some(id) {
            file.active = file.accounts.first().map(|a| a.id.clone());
        }
        self.save_accounts(file).await?;
        Ok(account)
    }

    /// Session ready to launch; renews the token if needed.
    /// `id = None` uses the active account.
    pub async fn session(&self, id: Option<&str>) -> Result<Session> {
        self.session_with_base(id).await.map(|(session, _)| session)
    }

    pub(crate) async fn session_with_base(
        &self,
        id: Option<&str>,
    ) -> Result<(Session, Option<String>)> {
        let account = self.resolve(id).await?;
        self.session_with_account(&account).await
    }

    /// The session of the Shard account `id`, renewed if it expired. The server only renews the
    /// last token it gave, so the sessions of an account go one at a time, also between processes:
    /// the next one finds the new token saved. This turn goes before `accounts_lock`, never after.
    async fn shard_login(&self, id: &str) -> Result<ShardLogin> {
        let turn = format!("session-{id}");
        let turn = take_turn(self.paths().root(), &turn, Some(RENEWAL_WAIT)).await;
        if turn.is_err() {
            tracing::warn!("the session is still being renewed; not waiting more");
        }
        let old = self
            .secret_get(shard_service(), id.to_owned())
            .await?
            .ok_or(AuthError::RefreshTokenMissing)?;
        let mut login: ShardLogin =
            serde_json::from_str(&old).map_err(|e| Error::json("Shard session", e))?;
        if yggdrasil::validate(self.http(), &login.base, &login.credentials).await? {
            return Ok(login);
        }
        // On its own task: if whoever asked for it gives up (a cancelled launch), the token that
        // the server has already changed is saved all the same.
        let (core, id) = (self.clone(), id.to_owned());
        tokio::spawn(async move {
            let _turn = turn;
            login.credentials =
                yggdrasil::refresh(core.http(), &login.base, &login.credentials).await?;
            let new = serde_json::to_string(&login).map_err(|e| Error::json("Shard session", e))?;
            let _guard = core.inner.accounts_lock.lock().await;
            let _accounts = core.save_turn("accounts").await;
            // Meanwhile the account may have been removed, or signed in again.
            if core.secret_get(shard_service(), id.clone()).await? == Some(old) {
                core.secret_set(shard_service(), id, new).await?;
            }
            Ok(login)
        })
        .await
        .map_err(|e| Error::Secrets(format!("task interrupted: {e}")))?
    }

    /// Validates or renews the session and saves only what changed. The name of a Microsoft
    /// account is corrected in `accounts.json` if Mojang changed it; `last_used` is set by
    /// `launch` when it opens the game.
    pub(crate) async fn session_with_account(
        &self,
        account: &Account,
    ) -> Result<(Session, Option<String>)> {
        let mut base = None;
        let session = match account.kind {
            AccountKind::Offline => Session {
                uuid: account.id.clone(),
                name: account.name.clone(),
                access_token: Secret::new("0"),
                user_type: UserType::Legacy,
            },
            AccountKind::Shard => {
                let login = self.shard_login(&account.id).await?;
                base = Some(login.base);
                Session {
                    uuid: login.credentials.selected_profile.id.simple().to_string(),
                    name: login.credentials.selected_profile.name,
                    access_token: Secret::new(login.credentials.access_token),
                    user_type: UserType::Mojang,
                }
            }
            AccountKind::Msa => {
                let launch = self.stored_msa_launch(account).await?;
                Session {
                    uuid: launch.player_uuid.simple().to_string(),
                    name: launch.player_name,
                    access_token: Secret::new(launch.access_token),
                    user_type: UserType::Msa,
                }
            }
        };
        if account.kind == AccountKind::Msa && account.name != session.name {
            self.update_accounts(|file| {
                if let Some(a) = file.accounts.iter_mut().find(|a| a.id == account.id) {
                    a.name = session.name.clone();
                }
                Ok(())
            })
            .await?;
        }
        Ok((session, base))
    }

    /// Marks the account as last used now. `launch` calls it with the game already open:
    /// rewriting `accounts.json` (with fsync) and notifying the UI must not delay startup.
    pub(crate) async fn mark_account_used(&self, id: &str) -> Result<()> {
        self.update_accounts(|file| {
            if let Some(a) = file.accounts.iter_mut().find(|a| a.id == id) {
                a.last_used = Some(now_secs());
            }
            Ok(())
        })
        .await
    }

    /// Updates the profile and renews only the session phases that have expired; the cadence is
    /// controlled by `minecraft-auth`.
    pub async fn refresh_account(&self, id: &str) -> Result<Account> {
        let account = self.find_account(id).await?;
        if account.kind != AccountKind::Msa {
            return Err(AuthError::OfflineAccount.into());
        }
        let profile = self.current_profile(&account).await?;
        self.update_msa_account(&profile).await
    }

    pub(crate) async fn resolve(&self, id: Option<&str>) -> Result<Account> {
        match id {
            Some(id) => self.find_account(id).await,
            None => self
                .accounts()
                .await?
                .active_account()
                .cloned()
                .ok_or_else(|| Error::AccountNotFound(String::new())),
        }
    }

    async fn msa_token_for(&self, id: Option<&str>) -> Result<(Account, Secret)> {
        let account = self.resolve(id).await?;
        if account.kind != AccountKind::Msa {
            return Err(AuthError::OfflineAccount.into());
        }
        let launch = self.stored_msa_launch(&account).await?;
        Ok((account, Secret::new(launch.access_token)))
    }

    /// Current profile (skins and capes) of a Microsoft account.
    pub async fn profile(&self, id: Option<&str>) -> Result<Profile> {
        let account = self.resolve(id).await?;
        if account.kind != AccountKind::Msa {
            return Err(AuthError::OfflineAccount.into());
        }
        let profile = self.current_profile(&account).await?;
        self.update_msa_account(&profile).await?;
        Ok(profile)
    }

    pub async fn set_skin_url(
        &self,
        id: Option<&str>,
        url: &str,
        variant: SkinVariant,
    ) -> Result<Profile> {
        let (_, token) = self.msa_token_for(id).await?;
        let profile =
            mc::set_skin_url(self.http(), &self.inner.endpoints, &token, url, variant).await?;
        self.update_msa_account(&profile).await?;
        Ok(profile)
    }

    pub async fn upload_skin(
        &self,
        id: Option<&str>,
        file: &Path,
        variant: SkinVariant,
    ) -> Result<Profile> {
        let (_, token) = self.msa_token_for(id).await?;
        let profile =
            mc::upload_skin(self.http(), &self.inner.endpoints, &token, file, variant).await?;
        self.update_msa_account(&profile).await?;
        Ok(profile)
    }

    pub async fn reset_skin(&self, id: Option<&str>) -> Result<Profile> {
        let (_, token) = self.msa_token_for(id).await?;
        let profile = mc::reset_skin(self.http(), &self.inner.endpoints, &token).await?;
        self.update_msa_account(&profile).await?;
        Ok(profile)
    }

    pub async fn show_cape(&self, id: Option<&str>, cape_id: &str) -> Result<Profile> {
        let (_, token) = self.msa_token_for(id).await?;
        mc::show_cape(self.http(), &self.inner.endpoints, &token, cape_id).await
    }

    pub async fn hide_cape(&self, id: Option<&str>) -> Result<Profile> {
        let (_, token) = self.msa_token_for(id).await?;
        mc::hide_cape(self.http(), &self.inner.endpoints, &token).await
    }
}

#[cfg(test)]
mod props;
#[cfg(test)]
mod renewal;
#[cfg(test)]
mod shard_session;
#[cfg(test)]
mod sign_in;
#[cfg(test)]
mod two_processes;
#[cfg(test)]
mod windows_limit;
