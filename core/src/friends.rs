//! LAB PROTOTYPE: this computer's place among friends (`shard-friends`, which the core does not
//! depend on): its key, in the system's keyring, and the turn that lets one Shard use it.

use std::fs::File;
use std::path::PathBuf;
use std::time::Duration;

use crate::file_lock::take_turn;
use crate::launcher::Core;
use crate::{Error, Result};

const KEY_SERVICE: &str = "shard.friends";
/// Another Shard of the same data folder that is closing lets go in this time.
const TURN_WAIT: Duration = Duration::from_millis(500);

/// This computer's key, for as long as nobody else uses it. It has no `Debug`.
pub struct FriendsSeat {
    /// None: the keyring no longer has it, and no new one was given.
    pub key: Option<[u8; 32]>,
    _turn: Option<File>,
}

impl Core {
    /// Where the friends are written. Without keys or addresses.
    pub fn friends_file(&self) -> PathBuf {
        self.paths().root().join("friends.json")
    }

    /// The key kept for `device` or, the first time, `new`, which is saved before returning it.
    /// `Ok(None)`: another Shard has these friends open, and two with the same key would throw
    /// each other out.
    ///
    /// Without a keyring there is no key: it is never written anywhere else.
    pub async fn friends_seat(
        &self,
        device: &str,
        new: Option<[u8; 32]>,
    ) -> Result<Option<FriendsSeat>> {
        let Ok(turn) = take_turn(self.paths().root(), "friends", Some(TURN_WAIT)).await else {
            return Ok(None);
        };
        let saved = self
            .secret_get(KEY_SERVICE.into(), device.to_owned())
            .await?;
        let key = match saved {
            Some(text) => hex::decode(text)
                .ok()
                .and_then(|k| k.try_into().ok())
                .ok_or_else(|| Error::Secrets("the key of this computer is damaged".into()))?,
            None => {
                let Some(new) = new else {
                    return Ok(Some(FriendsSeat {
                        key: None,
                        _turn: turn,
                    }));
                };
                self.secret_set(KEY_SERVICE.into(), device.to_owned(), hex::encode(new))
                    .await?;
                new
            }
        };
        Ok(Some(FriendsSeat {
            key: Some(key),
            _turn: turn,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::launcher::Options;
    use crate::secrets::{MemoryStore, SecretStore};

    async fn core(dir: &Path, secrets: Arc<MemoryStore>) -> Core {
        Core::open(Options {
            data_dir: Some(dir.to_path_buf()),
            offline: true,
            secrets: Some(secrets),
            ..Options::default()
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn the_key_is_made_once_and_stays_in_the_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::default());
        let c = core(dir.path(), secrets.clone()).await;
        let first = c.friends_seat("a1", Some([1; 32])).await.unwrap().unwrap();
        assert_eq!(first.key, Some([1; 32]));
        drop(first);
        for new in [Some([2; 32]), None] {
            let again = c.friends_seat("a1", new).await.unwrap().unwrap();
            assert_eq!(again.key, Some([1; 32]));
        }
        let lost = c.friends_seat("lost", None).await;
        assert_eq!(lost.unwrap().unwrap().key, None);
        assert_eq!(secrets.get(KEY_SERVICE, "lost").unwrap(), None);
        let other = c.friends_seat("b2", Some([3; 32])).await.unwrap().unwrap();
        assert_eq!(other.key, Some([3; 32]));
        assert_eq!(
            secrets.get(KEY_SERVICE, "a1").unwrap(),
            Some("01".repeat(32))
        );
        let mut folders = vec![dir.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for f in std::fs::read_dir(folder)
                .unwrap()
                .map(|f| f.unwrap().path())
            {
                if f.is_dir() {
                    folders.push(f);
                } else {
                    let bytes = std::fs::read(&f).unwrap();
                    let text = String::from_utf8_lossy(&bytes);
                    assert!(!text.contains(&"01".repeat(32)), "{}", f.display());
                }
            }
        }
    }

    #[tokio::test]
    async fn a_second_shard_does_not_use_the_same_key() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::default());
        let (a, b) = (
            core(dir.path(), secrets.clone()).await,
            core(dir.path(), secrets).await,
        );
        let seat = a.friends_seat("a1", Some([1; 32])).await.unwrap().unwrap();
        assert!(b.friends_seat("a1", Some([1; 32])).await.unwrap().is_none());
        drop(seat);
        assert!(b.friends_seat("a1", Some([1; 32])).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_damaged_key_is_an_error_and_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::default());
        secrets.set(KEY_SERVICE, "a1", "not a key").unwrap();
        let c = core(dir.path(), secrets.clone()).await;
        assert!(matches!(
            c.friends_seat("a1", Some([1; 32])).await,
            Err(Error::Secrets(_))
        ));
        assert_eq!(
            secrets.get(KEY_SERVICE, "a1").unwrap().as_deref(),
            Some("not a key")
        );
    }
}
