//! Secret store: the OS keyring in normal use, memory in tests. Secrets are never
//! written to JSON or logs.

use std::collections::HashMap;
use std::fmt;
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::sync::Mutex;

#[cfg(target_os = "linux")]
use keyring_core::api::CredentialStoreApi;
#[cfg(target_os = "linux")]
use secret_service::{EncryptionType, blocking::SecretService};
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
use zbus_secret_service_keyring_store::Store;

use crate::{Error, Result};

pub trait SecretStore: Send + Sync + fmt::Debug {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>>;
    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()>;
    /// Deletes the secret; it is not an error if it did not exist.
    fn delete(&self, service: &str, user: &str) -> Result<()>;
    /// An error if a new secret could not be saved now. The system may ask to unlock the keyring.
    fn can_save(&self) -> Result<()> {
        Ok(())
    }
}

/// System keyring: Secret Service, Credential Manager or Keychain.
#[derive(Debug, Default)]
pub struct KeyringStore;

/// The Credential Manager takes 2560 bytes per entry and `keyring` saves the text in UTF-16. On the
/// other systems a secret is always one entry.
static KEYRING: Split<Entries> = Split {
    entries: Entries {
        #[cfg(target_os = "linux")]
        store: Mutex::new(None),
    },
    max: if cfg!(windows) { Some(1280) } else { None },
};

impl SecretStore for KeyringStore {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        KEYRING.get(service, user)
    }

    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        KEYRING.set(service, user, secret)
    }

    fn delete(&self, service: &str, user: &str) -> Result<()> {
        KEYRING.delete(service, user)
    }

    /// The first step of a save. Saving a test entry is not an option: KeePassXC asks the person
    /// before deleting it.
    #[cfg(target_os = "linux")]
    fn can_save(&self) -> Result<()> {
        let unlock = || {
            let service = SecretService::connect(EncryptionType::Dh)?;
            let keyring = service.get_default_collection()?;
            if keyring.is_locked()? {
                keyring.unlock()?;
            }
            Ok(())
        };
        unlock().map_err(|e: secret_service::Error| no_access(&e))
    }
}

/// On Linux: the keyring answers, but it stays locked or has no default one to save in.
fn no_access(e: &dyn std::error::Error) -> Error {
    tracing::debug!(error = %e, "the keyring gives no access");
    Error::Secrets(
        "the system keyring is open but cannot be used: unlock it, or create a default keyring if \
         it has none"
            .into(),
    )
}

fn failed(e: keyring::Error) -> Error {
    match e {
        keyring::Error::NoStorageAccess(_) if cfg!(target_os = "linux") => no_access(&e),
        _ => Error::Secrets(e.to_string()),
    }
}

/// The entries of the system keyring, one per secret.
#[derive(Debug)]
struct Entries {
    /// On Linux the keyring is another program, which can start or restart while Shard is open.
    /// `keyring` connects only once per process, so the connection is kept here.
    #[cfg(target_os = "linux")]
    store: Mutex<Option<Arc<Store>>>,
}

#[cfg(target_os = "linux")]
impl Entries {
    /// Does `work` on the entry, and once more on a new connection if the one that was open no
    /// longer works.
    fn with<T>(
        &self,
        service: &str,
        user: &str,
        work: impl Fn(&keyring::Entry) -> keyring::Result<T>,
    ) -> Result<keyring::Result<T>> {
        let on = |store: &Store| {
            let inner = store.build(service, user, None)?;
            work(&keyring::Entry { inner })
        };
        let open = self.store.lock().unwrap().clone();
        if let Some(store) = &open {
            match on(store) {
                Err(e) if connection_failed(&e) => {}
                done => return Ok(done),
            }
        }
        Ok(on(&*self.connect(open)?))
    }

    /// A connection that is not `failed`: a new one, unless another thread has already made it.
    fn connect(&self, failed: Option<Arc<Store>>) -> Result<Arc<Store>> {
        let mut store = self.store.lock().unwrap();
        if let Some(open) = &*store
            && !failed.is_some_and(|failed| Arc::ptr_eq(open, &failed))
        {
            return Ok(open.clone());
        }
        *store = None;
        let new = Store::new().map_err(|e| {
            tracing::debug!(error = %e, "no connection with the keyring");
            Error::Secrets(
                "no system keyring answers; install or open one, such as GNOME Keyring, KWallet \
                 or KeePassXC"
                    .into(),
            )
        })?;
        *store = Some(new.clone());
        Ok(new)
    }
}

/// D-Bus failed. When the person closes the question of the keyring the error can also be a
/// `PlatformFailure`, but with no source: they are not asked again.
#[cfg(target_os = "linux")]
fn connection_failed(error: &keyring::Error) -> bool {
    matches!(error, keyring::Error::PlatformFailure(e) if e.source().is_some())
}

#[cfg(not(target_os = "linux"))]
impl Entries {
    fn with<T>(
        &self,
        service: &str,
        user: &str,
        work: impl Fn(&keyring::Entry) -> keyring::Result<T>,
    ) -> Result<keyring::Result<T>> {
        Ok(keyring::Entry::new(service, user).and_then(|entry| work(&entry)))
    }
}

impl SecretStore for Entries {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        match self.with(service, user, |entry| entry.get_password())? {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        self.with(service, user, |entry| entry.set_password(secret))?
            .map_err(failed)
    }

    fn delete(&self, service: &str, user: &str) -> Result<()> {
        match self.with(service, user, |entry| entry.delete_credential())? {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(failed(e)),
        }
    }
}

/// How the entry of a secret saved in parts begins. The group of its parts and the SHA-256 of the
/// whole secret follow.
const IN_PARTS: &str = "shard-parts:";

/// The parts of a secret are the users `<user>.<group><number>`, from 0 and without gaps.
const GROUPS: [&str; 2] = ["a", "b"];

/// Saves in several entries the secrets that do not fit in one.
///
/// A save writes the group of parts that is not in use and changes the entry of the secret at the
/// end. One that is cut halfway leaves the previous secret, and with the hash the parts of two
/// saves never pass for a secret.
#[derive(Debug)]
pub(crate) struct Split<S> {
    pub(crate) entries: S,
    /// UTF-16 units that fit in an entry; `None` if there is no limit.
    pub(crate) max: Option<usize>,
}

impl<S: SecretStore> Split<S> {
    fn parts(&self, service: &str, user: &str, group: &str) -> Result<Vec<String>> {
        let mut parts = Vec::new();
        while let Some(part) = self
            .entries
            .get(service, &part_user(user, group, parts.len()))?
        {
            parts.push(part);
        }
        Ok(parts)
    }

    /// From the last to the first: if it is cut, no gap hides the ones that are left.
    fn clear(&self, service: &str, user: &str, group: &str) -> Result<()> {
        for n in (0..self.parts(service, user, group)?.len()).rev() {
            self.entries.delete(service, &part_user(user, group, n))?;
        }
        Ok(())
    }

    fn set_in_parts(
        &self,
        service: &str,
        user: &str,
        secret: &str,
        group: &str,
        max: usize,
    ) -> Result<()> {
        self.clear(service, user, group)?;
        for (n, part) in cut(secret, max).into_iter().enumerate() {
            self.entries
                .set(service, &part_user(user, group, n), part)?;
        }
        let head = format!("{IN_PARTS}{group}:{}", hash(secret));
        self.entries.set(service, user, &head)
    }
}

impl<S: SecretStore> SecretStore for Split<S> {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        let mut previous = None;
        loop {
            let head = self.entries.get(service, user)?;
            let Some((group, expected)) = head.as_deref().and_then(in_parts) else {
                return Ok(head);
            };
            let secret = self.parts(service, user, group)?.concat();
            if hash(&secret) == expected {
                return Ok(Some(secret));
            }
            // If another Shard saved while the parts were read, the entry is now another one.
            if head == previous {
                tracing::warn!(service, "a secret of the keyring is not whole");
                return Ok(None);
            }
            previous = head;
        }
    }

    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        let Some(max) = self.max else {
            return self.entries.set(service, user, secret);
        };
        let mut unused = GROUPS.to_vec();
        if secret.encode_utf16().count() <= max {
            self.entries.set(service, user, secret)?;
        } else {
            let head = self.entries.get(service, user)?;
            let in_use = head.as_deref().and_then(in_parts).map(|(group, _)| group);
            let group = if in_use == Some("a") { "b" } else { "a" };
            if let Err(e) = self.set_in_parts(service, user, secret, group, max) {
                let _ = self.clear(service, user, group);
                return Err(e);
            }
            unused.retain(|g| *g != group);
        }
        for group in unused {
            // The secret is already saved; the next save or the deletion tries again.
            if let Err(e) = self.clear(service, user, group) {
                tracing::warn!(service, error = %e, "old parts of a secret stay in the keyring");
            }
        }
        Ok(())
    }

    fn delete(&self, service: &str, user: &str) -> Result<()> {
        self.entries.delete(service, user)?;
        if self.max.is_some() {
            for group in GROUPS {
                self.clear(service, user, group)?;
            }
        }
        Ok(())
    }
}

fn part_user(user: &str, group: &str, n: usize) -> String {
    format!("{user}.{group}{n}")
}

/// The group and the hash, if `head` is the entry of a secret saved in parts.
fn in_parts(head: &str) -> Option<(&str, &str)> {
    head.strip_prefix(IN_PARTS)?.split_once(':')
}

fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// Pieces of at most `max` UTF-16 units, without breaking a character.
fn cut(secret: &str, max: usize) -> Vec<&str> {
    let (mut pieces, mut start, mut units) = (Vec::new(), 0, 0);
    for (at, c) in secret.char_indices() {
        if units + c.len_utf16() > max {
            pieces.push(&secret[start..at]);
            (start, units) = (at, 0);
        }
        units += c.len_utf16();
    }
    pieces.push(&secret[start..]);
    pieces
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    items: Mutex<HashMap<(String, String), String>>,
}

impl fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.items.lock().map(|m| m.len()).unwrap_or(0);
        f.debug_struct("MemoryStore").field("items", &n).finish()
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        Ok(self
            .items
            .lock()
            .unwrap()
            .get(&(service.to_owned(), user.to_owned()))
            .cloned())
    }

    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        self.items
            .lock()
            .unwrap()
            .insert((service.to_owned(), user.to_owned()), secret.to_owned());
        Ok(())
    }

    fn delete(&self, service: &str, user: &str) -> Result<()> {
        self.items
            .lock()
            .unwrap()
            .remove(&(service.to_owned(), user.to_owned()));
        Ok(())
    }
}

/// Secret string that is not shown in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// The keyring of Windows without Windows: in memory, but it refuses what the real one refuses
    /// (`validate_password` of `windows-native-keyring-store`).
    #[derive(Debug, Default)]
    pub(crate) struct CredentialManager(MemoryStore);

    impl CredentialManager {
        pub(crate) fn count(&self) -> usize {
            self.0.items.lock().unwrap().len()
        }
    }

    impl SecretStore for CredentialManager {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
            self.0.get(service, user)
        }

        fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
            // CRED_MAX_CREDENTIAL_BLOB_SIZE
            if secret.encode_utf16().count() * 2 > 2560 {
                return Err(Error::Secrets(
                    keyring::Error::TooLong("password encoded as UTF-16".into(), 2560).to_string(),
                ));
            }
            self.0.set(service, user, secret)
        }

        fn delete(&self, service: &str, user: &str) -> Result<()> {
            self.0.delete(service, user)
        }
    }

    /// Sample text as long as asked, different for each `seed`.
    fn sample(seed: usize, len: usize) -> String {
        (0..)
            .flat_map(|n| format!("{seed}:{n} ñ🎮 ").chars().collect::<Vec<_>>())
            .take(len)
            .collect()
    }

    fn roundtrip(store: &dyn SecretStore) {
        let (svc, user) = ("shard.test", "prueba");
        store.delete(svc, user).unwrap();
        assert_eq!(store.get(svc, user).unwrap(), None);
        store.set(svc, user, "valor-de-prueba").unwrap();
        assert_eq!(
            store.get(svc, user).unwrap().as_deref(),
            Some("valor-de-prueba")
        );
        store.delete(svc, user).unwrap();
        assert_eq!(store.get(svc, user).unwrap(), None);
    }

    #[test]
    fn memoria() {
        roundtrip(&MemoryStore::default());
    }

    /// Uses the real keyring with a temporary entry: `cargo test -- --ignored keyring`.
    #[test]
    #[ignore = "toca el keyring del sistema"]
    fn keyring_del_sistema() {
        roundtrip(&KeyringStore);
    }

    /// A Microsoft session in the real keyring: only where the machine of the tests is a throwaway
    /// one with a keyring, which is the Windows of the CI.
    #[test]
    #[cfg_attr(not(windows), ignore = "touches the system keyring")]
    fn the_system_keyring_keeps_a_secret_as_long_as_a_microsoft_session() {
        struct Entry(String);
        impl Drop for Entry {
            fn drop(&mut self) {
                let _ = KeyringStore.delete(&self.0, "steve");
            }
        }
        let entry = Entry(format!("shard.test.{}", uuid::Uuid::new_v4().simple()));
        let service = entry.0.as_str();
        // Saved, renewed longer, renewed shorter and replaced by one that fits in an entry.
        for (seed, len) in [8000, 12000, 5000, 100].into_iter().enumerate() {
            let secret = sample(seed, len);
            KeyringStore.set(service, "steve", &secret).unwrap();
            let read = KeyringStore.get(service, "steve").unwrap();
            assert!(read == Some(secret), "{len} characters do not come back");
        }
        KeyringStore
            .set(service, "steve", &sample(9, 8000))
            .unwrap();
        KeyringStore.delete(service, "steve").unwrap();
        assert_eq!(KeyringStore.get(service, "steve").unwrap(), None);
    }

    impl SecretStore for &CredentialManager {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
            (*self).get(service, user)
        }

        fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
            (*self).set(service, user, secret)
        }

        fn delete(&self, service: &str, user: &str) -> Result<()> {
            (*self).delete(service, user)
        }
    }

    /// The code of the real keyring with the limit of Windows.
    pub(crate) fn split<S>(entries: S) -> Split<S> {
        Split {
            entries,
            max: Some(1280),
        }
    }

    /// The keyring of Windows, where `what` happens before the operation number `at`.
    #[derive(Debug)]
    struct Interrupted {
        store: CredentialManager,
        at: usize,
        what: fn(&CredentialManager) -> Result<()>,
        /// Nothing works any more after `at`, as when the process dies.
        dies: bool,
        done: AtomicUsize,
    }

    impl Interrupted {
        fn step(&self) -> Result<&CredentialManager> {
            let n = self.done.fetch_add(1, Ordering::SeqCst);
            if n == self.at {
                (self.what)(&self.store)?;
            }
            if self.dies && n > self.at {
                return Err(Error::Secrets("dead".into()));
            }
            Ok(&self.store)
        }
    }

    impl SecretStore for Interrupted {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
            self.step()?.get(service, user)
        }

        fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
            self.step()?.set(service, user, secret)
        }

        fn delete(&self, service: &str, user: &str) -> Result<()> {
            self.step()?.delete(service, user)
        }
    }

    /// Runs `work` on a keyring that already has `before`, with `what` at each one of its
    /// operations in turn, and gives what is left to `check`.
    fn at_every_step(
        before: &str,
        dies: bool,
        what: fn(&CredentialManager) -> Result<()>,
        work: impl Fn(&Split<Interrupted>),
        check: impl Fn(&CredentialManager),
    ) {
        for at in 0.. {
            let store = CredentialManager::default();
            split(&store).set("s", "u", before).unwrap();
            let secrets = split(Interrupted {
                store,
                at,
                what,
                dies,
                done: AtomicUsize::new(0),
            });
            work(&secrets);
            check(&secrets.entries.store);
            if secrets.entries.done.into_inner() <= at {
                assert!(at > 5, "only {at} operations: the secret was not in parts");
                return;
            }
        }
    }

    #[test]
    fn a_long_secret_is_replaced_and_deleted_whole() {
        let store = CredentialManager::default();
        let secrets = split(&store);
        for (seed, len) in [100, 12000, 5000, 8000, 1000, 1500].into_iter().enumerate() {
            let secret = sample(seed, len);
            secrets.set("s", "u", &secret).unwrap();
            // Nothing of the previous one is left.
            let parts = cut(&secret, 1280).len();
            let expected = if parts == 1 { 1 } else { 1 + parts };
            assert_eq!(store.count(), expected);
            assert_eq!(secrets.get("s", "u").unwrap(), Some(secret));
        }
        secrets.delete("s", "u").unwrap();
        assert_eq!(secrets.get("s", "u").unwrap(), None);
        assert_eq!(store.count(), 0);
    }

    #[test]
    fn a_secret_that_fits_is_one_entry_as_it_is() {
        let fits = "x".repeat(1280);
        let store = CredentialManager::default();
        split(&store).set("s", "u", &fits).unwrap();
        assert_eq!(store.get("s", "u").unwrap(), Some(fits));
        assert_eq!(store.count(), 1);

        // Without a limit, any length.
        let long = sample(1, 8000);
        let secrets = Split {
            entries: MemoryStore::default(),
            max: None,
        };
        secrets.set("s", "u", &long).unwrap();
        assert_eq!(secrets.entries.get("s", "u").unwrap(), Some(long));
        assert_eq!(secrets.entries.items.lock().unwrap().len(), 1);
    }

    /// The process dies or the keyring fails at any point of a save: the previous session stays
    /// (or the new one, if it was already saved), and it can still be deleted whole.
    #[test]
    fn a_save_cut_halfway_leaves_a_whole_secret() {
        let after = sample(2, 5000);
        for (before, dies) in [(100, true), (100, false), (6000, true), (6000, false)] {
            let before = sample(1, before);
            at_every_step(
                &before,
                dies,
                |_| Err(Error::Secrets("cut".into())),
                |secrets| {
                    let _ = secrets.set("s", "u", &after);
                },
                |store| {
                    let read = split(store).get("s", "u").unwrap();
                    assert!(read.as_ref() == Some(&before) || read.as_ref() == Some(&after));
                    split(store).delete("s", "u").unwrap();
                    assert_eq!(store.count(), 0);
                },
            );
        }
    }

    #[test]
    fn a_deletion_cut_halfway_is_finished_by_the_next_one() {
        at_every_step(
            &sample(1, 6000),
            true,
            |_| Err(Error::Secrets("cut".into())),
            |secrets| {
                let _ = secrets.delete("s", "u");
            },
            |store| {
                split(store).delete("s", "u").unwrap();
                assert_eq!(store.count(), 0);
            },
        );
    }

    /// Another Shard saves while this one reads.
    #[test]
    fn a_read_never_mixes_two_saves() {
        let (before, after) = (sample(1, 6000), sample(2, 5000));
        at_every_step(
            &before,
            false,
            |store| split(store).set("s", "u", &sample(2, 5000)),
            |secrets| {
                let read = secrets.get("s", "u").unwrap();
                assert!(read.as_ref() == Some(&before) || read.as_ref() == Some(&after));
            },
            |_| {},
        );
    }

    /// `Core::secret_set` orders two saves at once. Where it cannot (two data folders with the same
    /// account), the worst is having to sign in again.
    #[test]
    fn two_saves_without_order_never_make_a_mixed_secret() {
        let (one, other) = (sample(2, 5000), sample(3, 7000));
        at_every_step(
            &sample(1, 6000),
            false,
            |store| split(store).set("s", "u", &sample(2, 5000)),
            |secrets| secrets.set("s", "u", &other).unwrap(),
            |store| {
                let read = split(store).get("s", "u").unwrap();
                assert!(
                    read.is_none() || read.as_ref() == Some(&one) || read.as_ref() == Some(&other)
                );
            },
        );
    }

    #[test]
    fn a_secret_that_lacks_a_part_is_no_secret() {
        let store = CredentialManager::default();
        split(&store).set("s", "u", &sample(1, 6000)).unwrap();
        store.delete("s", "u.a1").unwrap();
        assert_eq!(split(&store).get("s", "u").unwrap(), None);
    }

    #[test]
    fn secret_no_se_muestra() {
        assert_eq!(format!("{:?}", Secret::new("abc")), "Secret(***)");
    }
}
