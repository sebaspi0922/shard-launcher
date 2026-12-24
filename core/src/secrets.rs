//! Secret store: the OS keyring in normal use, memory in tests. Secrets are never
//! written to JSON or logs.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use crate::{Error, Result};

pub trait SecretStore: Send + Sync + fmt::Debug {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>>;
    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()>;
    /// Deletes the secret; it is not an error if it did not exist.
    fn delete(&self, service: &str, user: &str) -> Result<()>;
}

/// System keyring: Secret Service, Credential Manager or Keychain.
#[derive(Debug, Default)]
pub struct KeyringStore;

impl SecretStore for KeyringStore {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>> {
        match entry(service, user)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::Secrets(e.to_string())),
        }
    }

    fn set(&self, service: &str, user: &str, secret: &str) -> Result<()> {
        entry(service, user)?
            .set_password(secret)
            .map_err(|e| Error::Secrets(e.to_string()))
    }

    fn delete(&self, service: &str, user: &str) -> Result<()> {
        match entry(service, user)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(Error::Secrets(e.to_string())),
        }
    }
}

fn entry(service: &str, user: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(service, user).map_err(|e| Error::Secrets(e.to_string()))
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

    #[test]
    fn secret_no_se_muestra() {
        assert_eq!(format!("{:?}", Secret::new("abc")), "Secret(***)");
    }
}
