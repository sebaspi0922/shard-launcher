//! The list of friends, in one file. No keys: the one of this computer lives in the keyring.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use iroh::EndpointId;
use serde::{Deserialize, Serialize};

use crate::code::{Token, random};
use crate::text;

/// Friends at most: each one is a connection.
pub const MAX_FRIENDS: usize = 100;
/// Requests waiting for this person's answer.
pub const MAX_ASKING: usize = 10;
/// Requests of this person waiting for an answer.
pub const MAX_ASKED: usize = 10;
/// Links given that nobody used yet.
const MAX_LINKS: usize = 10;
/// How long a link is good for, and how long an unanswered request is remembered.
pub const LINK_SECS: i64 = 7 * 86_400;
const ASKED_SECS: i64 = 14 * 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: EndpointId,
    /// The one they had when they were added: a friend cannot take someone else's name later.
    pub name: String,
}

/// A request sent by this person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub id: EndpointId,
    /// Empty until the other computer answers.
    #[serde(default)]
    pub name: String,
    pub(crate) token: String,
    pub(crate) at: i64,
}

/// A link that was given and nobody used yet. Only its hash is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Given {
    hash: String,
    until: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    pub(crate) schema: u32,
    /// Name of this list's key in the keyring.
    pub device: String,
    /// How friends see this person.
    #[serde(default)]
    pub name: String,
    /// The person read what this uses and turned it on.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub friends: Vec<Person>,
    /// They want to be friends and wait for an answer.
    #[serde(default)]
    pub asking: Vec<Person>,
    #[serde(default)]
    pub asked: Vec<Asked>,
    #[serde(default)]
    pub blocked: Vec<Person>,
    #[serde(default)]
    links: Vec<Given>,
    /// What a later version wrote.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            schema: 1,
            device: data_encoding::HEXLOWER.encode(&random::<16>()),
            name: String::new(),
            enabled: false,
            friends: Vec::new(),
            asking: Vec::new(),
            asked: Vec::new(),
            blocked: Vec::new(),
            links: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }
}

/// What this book says about a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Friend,
    /// This person asked and the other has not answered.
    Asked,
    /// The other asked and this person has not answered.
    Asking,
    Blocked,
    Stranger,
}

fn hash(token: &Token) -> String {
    data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, token).as_ref())
}

fn has(list: &[Person], id: &EndpointId) -> bool {
    list.iter().any(|p| p.id == *id)
}

impl Book {
    /// The book in `path`, or a new one if there is none. One that cannot be read is an error:
    /// starting over would erase the friends on the next save.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut book: Self = serde_json::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if book.schema != 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the friends file comes from a newer Shard",
            ));
        }
        // The file can be edited by hand: the names are checked again.
        for p in book
            .friends
            .iter_mut()
            .chain(&mut book.asking)
            .chain(&mut book.blocked)
        {
            p.name = text::name(&p.name).unwrap_or_else(|| p.id.fmt_short().to_string());
        }
        Ok(book)
    }

    /// Writes it whole next to the good one and then replaces it.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    }

    pub fn standing(&self, id: &EndpointId) -> Standing {
        if has(&self.blocked, id) {
            Standing::Blocked
        } else if has(&self.friends, id) {
            Standing::Friend
        } else if self.asked.iter().any(|a| a.id == *id) {
            Standing::Asked
        } else if has(&self.asking, id) {
            Standing::Asking
        } else {
            Standing::Stranger
        }
    }

    /// Someone may know this computer by its key, also with the friends turned off.
    pub fn has_people(&self) -> bool {
        !(self.friends.is_empty() && self.asking.is_empty() && self.asked.is_empty())
    }

    pub fn name_of(&self, id: &EndpointId) -> Option<&str> {
        self.friends
            .iter()
            .chain(&self.asking)
            .find(|p| p.id == *id)
            .map(|p| p.name.as_str())
    }

    /// Forgets a computer everywhere except in the blocked ones.
    pub(crate) fn forget(&mut self, id: &EndpointId) -> Option<Person> {
        let known = self
            .friends
            .iter()
            .chain(&self.asking)
            .find(|p| p.id == *id)
            .cloned();
        self.friends.retain(|p| p.id != *id);
        self.asking.retain(|p| p.id != *id);
        self.asked.retain(|a| a.id != *id);
        known
    }

    pub(crate) fn befriend(&mut self, p: Person) -> bool {
        if self.friends.len() >= MAX_FRIENDS {
            return false;
        }
        self.forget(&p.id);
        self.friends.push(p);
        true
    }

    /// A new token for a link, good until `now` + [`LINK_SECS`].
    pub(crate) fn give_token(&mut self, now: i64) -> Token {
        let token = random();
        self.links.push(Given {
            hash: hash(&token),
            until: now.saturating_add(LINK_SECS),
        });
        let extra = self.links.len().saturating_sub(MAX_LINKS);
        self.links.drain(..extra);
        token
    }

    /// Uses up the token; `false` if it was never given, was already used or expired. A clock
    /// that went back does not make it last longer than it would have.
    pub(crate) fn use_token(&mut self, token: &str, now: i64) -> bool {
        let Some(token) = data_encoding::HEXLOWER
            .decode(token.as_bytes())
            .ok()
            .and_then(|t| Token::try_from(t).ok())
        else {
            return false;
        };
        let wanted = hash(&token);
        self.expire(now);
        let before = self.links.len();
        self.links.retain(|l| l.hash != wanted);
        self.links.len() < before
    }

    /// Someone could use a link of this person's.
    pub(crate) fn has_links(&self) -> bool {
        !self.links.is_empty()
    }

    /// Takes away what expired. `true` if there was something.
    pub(crate) fn expire(&mut self, now: i64) -> bool {
        let before = self.links.len() + self.asked.len();
        self.links
            .retain(|l| l.until > now && l.until <= now.saturating_add(LINK_SECS));
        self.asked.retain(|a| {
            a.at <= now.saturating_add(ASKED_SECS) && a.at.saturating_add(ASKED_SECS) > now
        });
        before != self.links.len() + self.asked.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn person(n: u8, name: &str) -> Person {
        Person {
            id: iroh::SecretKey::from_bytes(&[n; 32]).public(),
            name: name.into(),
        }
    }

    fn hexed(t: &Token) -> String {
        data_encoding::HEXLOWER.encode(t)
    }

    #[test]
    fn a_token_works_once_and_for_a_week() {
        let mut b = Book::default();
        let t = b.give_token(NOW);
        assert!(!b.use_token(&hexed(&[0; 16]), NOW));
        assert!(!b.use_token("not a token", NOW));
        assert!(b.use_token(&hexed(&t), NOW + LINK_SECS - 1));
        assert!(!b.use_token(&hexed(&t), NOW), "used twice");
        let t = b.give_token(NOW);
        assert!(!b.use_token(&hexed(&t), NOW + LINK_SECS), "expired");
        // The clock goes a month back: the link does not live for five weeks.
        let t = b.give_token(NOW);
        assert!(!b.use_token(&hexed(&t), NOW - 30 * 86_400));
    }

    #[test]
    fn it_is_saved_whole_and_keeps_what_it_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("friends.json");
        let mut b = Book::load(&path).unwrap();
        b.befriend(person(1, "Ana"));
        let token = b.give_token(NOW);
        b.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains(&hexed(&token)),
            "the token itself is not on disk"
        );
        fs::write(&path, text.replacen('{', "{\"later\": [1],", 1)).unwrap();
        let again = Book::load(&path).unwrap();
        assert_eq!(again.friends, b.friends);
        again.save(&path).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("later"));
        assert!(!dir.path().join("friends.json.tmp").exists());
    }

    #[test]
    fn a_broken_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("friends.json");
        for bad in ["", "{", "{\"schema\":2,\"device\":\"x\"}"] {
            fs::write(&path, bad).unwrap();
            assert!(Book::load(&path).is_err(), "{bad}");
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }

    #[test]
    fn blocking_wins_over_everything() {
        let mut b = Book::default();
        let p = person(1, "Ana");
        assert_eq!(b.standing(&p.id), Standing::Stranger);
        b.asking.push(p.clone());
        assert_eq!(b.standing(&p.id), Standing::Asking);
        b.enabled = false;
        assert!(b.has_people() && !Book::default().has_people());
        b.befriend(p.clone());
        assert_eq!((b.standing(&p.id), b.asking.len()), (Standing::Friend, 0));
        b.blocked.push(p.clone());
        assert_eq!(b.standing(&p.id), Standing::Blocked);
    }

    #[test]
    fn a_name_edited_by_hand_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("friends.json");
        let mut b = Book::default();
        b.friends.push(person(1, "Ana\u{202e}"));
        b.save(&path).unwrap();
        assert_eq!(
            Book::load(&path).unwrap().friends[0].name,
            b.friends[0].id.fmt_short().to_string()
        );
    }
}
