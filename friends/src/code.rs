//! The two ways of adding a friend.
//!
//! - [`Code`], short enough to say out loud. It cannot hold a key, so it is the key: both sides
//!   derive the same temporary key from it, one waits there for a few minutes and the other
//!   dials it. All it hands over is the link below.
//! - [`Link`]: the key of the computer and a token that is good for one request. It can be sent
//!   while the other person is away.

use std::fmt;
use std::num::NonZeroU32;
use std::str::FromStr;

use iroh::{EndpointId, SecretKey};
use ring::rand::{SecureRandom, SystemRandom};

/// Without I, L, O and U, which are taken for others or make words.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Nine random characters (45 bits) and one that notices a typo.
const CODE_LEN: usize = 10;
/// Makes trying every code against the published key take too long for the minutes it lives:
/// 2^45 codes with 300 000 rounds each.
const ROUNDS: NonZeroU32 = NonZeroU32::new(300_000).unwrap();
const SALT: &[u8] = b"shard/friends/code/1";

const LINK_PREFIX: &str = "shard://friend/";
const LINK_VERSION: u8 = 1;
pub const TOKEN_LEN: usize = 16;
/// Longest text worth reading.
const MAX_INPUT: usize = 200;

pub type Token = [u8; TOKEN_LEN];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("this is neither a friend code nor a friend link")]
    Unknown,
    #[error("the code has a typo")]
    Typo,
    #[error("the link is incomplete or damaged")]
    BadLink,
    #[error("the link comes from a newer Shard")]
    Newer,
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    // Only fails if the system has no random numbers at all: nothing here is safe then.
    SystemRandom::new()
        .fill(&mut out)
        .expect("random numbers from the system");
    out
}

/// A short code, without its dash.
#[derive(Clone, PartialEq, Eq)]
pub struct Code([u8; CODE_LEN]);

fn check(digits: &[u8]) -> u8 {
    // Odd weights: any single wrong character and most swaps change it.
    let sum: u32 = digits
        .iter()
        .zip(0u32..)
        .map(|(d, i)| u32::from(*d) * (2 * i + 1))
        .sum();
    (sum % 32) as u8
}

impl Code {
    pub fn random() -> Self {
        let mut out = [0; CODE_LEN];
        let bytes: [u8; CODE_LEN - 1] = random();
        for (o, b) in out.iter_mut().zip(bytes) {
            *o = b % 32;
        }
        out[CODE_LEN - 1] = check(&out[..CODE_LEN - 1]);
        Self(out)
    }

    /// The temporary key. Slow on purpose: not for the thread that paints.
    pub fn key(&self) -> SecretKey {
        let mut out = [0; 32];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            SALT,
            &self.0,
            &mut out,
        );
        SecretKey::from_bytes(&out)
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, d) in self.0.iter().enumerate() {
            if i == CODE_LEN / 2 {
                f.write_str("-")?;
            }
            write!(f, "{}", ALPHABET[usize::from(*d)] as char)?;
        }
        Ok(())
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code(***)")
    }
}

impl FromStr for Code {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, ParseError> {
        let mut digits = Vec::with_capacity(CODE_LEN);
        for c in s.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let d = ALPHABET.iter().position(|a| char::from(*a) == c);
            digits.push(d.ok_or(ParseError::Unknown)? as u8);
            if digits.len() > CODE_LEN {
                return Err(ParseError::Unknown);
            }
        }
        let code = Self(digits.try_into().map_err(|_| ParseError::Unknown)?);
        if check(&code.0[..CODE_LEN - 1]) != code.0[CODE_LEN - 1] {
            return Err(ParseError::Typo);
        }
        Ok(code)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    pub peer: EndpointId,
    pub token: Token,
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut raw = vec![LINK_VERSION];
        raw.extend(self.peer.as_bytes());
        raw.extend(self.token);
        let text = data_encoding::BASE32_NOPAD
            .encode(&raw)
            .to_ascii_lowercase();
        write!(f, "{LINK_PREFIX}{text}")
    }
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Link({}, ***)", self.peer.fmt_short())
    }
}

impl FromStr for Link {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, ParseError> {
        let body = s.strip_prefix(LINK_PREFIX).ok_or(ParseError::Unknown)?;
        let raw = data_encoding::BASE32_NOPAD
            .decode(body.to_ascii_uppercase().as_bytes())
            .map_err(|_| ParseError::BadLink)?;
        let (version, rest) = raw.split_first().ok_or(ParseError::BadLink)?;
        if *version != LINK_VERSION {
            return Err(ParseError::Newer);
        }
        let (peer, token) = rest.split_first_chunk::<32>().ok_or(ParseError::BadLink)?;
        Ok(Self {
            peer: EndpointId::from_bytes(peer).map_err(|_| ParseError::BadLink)?,
            token: token.try_into().map_err(|_| ParseError::BadLink)?,
        })
    }
}

/// What the person pasted or typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    Code(Code),
    Link(Link),
}

impl FromStr for Address {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, ParseError> {
        let s = s.trim();
        if s.len() > MAX_INPUT {
            return Err(ParseError::Unknown);
        }
        if s.starts_with(LINK_PREFIX) {
            s.parse().map(Self::Link)
        } else {
            s.parse().map(Self::Code)
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_code_survives_how_people_write_it() {
        for _ in 0..50 {
            let code = Code::random();
            let shown = code.to_string();
            assert_eq!(shown.len(), 11, "{shown}");
            let sloppy = format!(
                " {} ",
                shown
                    .to_lowercase()
                    .replace('-', " ")
                    .replace('0', "o")
                    .replace('1', "l")
            );
            assert_eq!(
                sloppy.parse::<Address>(),
                Ok(Address::Code(code)),
                "{shown}"
            );
        }
    }

    #[test]
    fn a_wrong_character_is_a_typo() {
        let shown = Code::random().to_string();
        for (i, was) in shown.char_indices().filter(|(_, c)| *c != '-') {
            for new in ALPHABET
                .iter()
                .map(|b| char::from(*b))
                .filter(|c| *c != was)
            {
                let mut typo = shown.clone();
                typo.replace_range(i..=i, &new.to_string());
                assert_eq!(
                    typo.parse::<Code>(),
                    Err(ParseError::Typo),
                    "{shown} {typo}"
                );
            }
        }
    }

    #[test]
    fn the_same_code_gives_the_same_key() {
        let code: Code = "00000-00000".parse().unwrap();
        assert_eq!(code.key().public(), code.clone().key().public());
        assert_ne!(code.key().public(), Code::random().key().public());
        assert_eq!(format!("{code:?}"), "Code(***)");
    }

    #[test]
    fn links() {
        let link = Link {
            peer: SecretKey::from_bytes(&[7; 32]).public(),
            token: [9; TOKEN_LEN],
        };
        let shown = link.to_string();
        assert_eq!(shown.parse::<Address>(), Ok(Address::Link(link.clone())));
        assert!(!format!("{link:?}").contains("090909"));
        assert_eq!(
            shown[..shown.len() - 3].parse::<Link>(),
            Err(ParseError::BadLink)
        );
        assert_eq!("shard://friend/".parse::<Link>(), Err(ParseError::BadLink));
        assert_eq!(
            "shard://friend/AIAA".parse::<Link>(),
            Err(ParseError::Newer)
        );
        assert_eq!(
            "https://evil.example/".parse::<Address>(),
            Err(ParseError::Unknown)
        );
        assert_eq!(
            "0".repeat(5000).parse::<Address>(),
            Err(ParseError::Unknown)
        );
    }

    proptest! {
        #[test]
        fn any_text_is_read_without_panicking(s in "(shard://friend/)?.{0,120}") {
            let _ = s.parse::<Address>();
        }
    }
}
