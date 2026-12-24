//! What travels between two friends: short JSON messages, each with its length in front, over
//! one encrypted stream.
//!
//! There are no clocks in it. How long an invitation lasts is a number of seconds that each side
//! counts by itself, so two computers with a different time understand each other.

use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};

use crate::code::TOKEN_LEN;
use crate::text;

/// Version of these messages. A Shard with another one says hello and nothing else.
pub const PROTO: u32 = 1;
/// The connection between two computers, and the short one that hands over a link.
pub const ALPN: &[u8] = b"shard/friends/lab";
pub const ALPN_CODE: &[u8] = b"shard/friends/lab/code";
/// Largest message. Every one of ours fits in a fraction of it.
pub const MAX_FRAME: usize = 1024;

/// The world a friend has open, as much as the others need to know before being invited. Neither
/// its name nor its address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct World {
    pub mc: String,
    pub loader: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader_version: Option<String>,
    /// Mods it has besides e4mc and what e4mc needs.
    #[serde(default)]
    pub mods: u16,
}

impl World {
    pub fn is_valid(&self) -> bool {
        text::version(&self.mc)
            && text::loader(&self.loader)
            && self.loader_version.as_deref().is_none_or(text::version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    /// The first message of each side. `boot` is a different number each time Shard opens.
    Hello {
        proto: u32,
        #[serde(default)]
        name: String,
        #[serde(default)]
        boot: u64,
        /// Token of the link, in hexadecimal: "I want to be your friend".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<String>,
    },
    /// "You are in my list", with the world open now, if any. Again whenever it changes.
    Friend {
        #[serde(default)]
        world: Option<World>,
    },
    /// Come to the world I have open. It lasts `secs`.
    Invite {
        id: String,
        secs: u32,
        world: World,
    },
    /// That invitation is no longer good.
    Gone {
        id: String,
    },
    /// The person accepted: what is the address?
    Join {
        id: String,
    },
    /// This one. Only as an answer to `Join`.
    Come {
        id: String,
        domain: String,
    },
    Decline {
        id: String,
    },
    /// Something a later version sends: ignored, but it counts for the limit.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    /// Too long, not JSON or with a value that cannot be. The other side does not follow the
    /// protocol: the connection ends.
    #[error("invalid message")]
    Invalid,
    #[error("the connection ended")]
    Closed,
}

/// Length of an invitation's id, in hexadecimal.
const ID_HEX: usize = 32;

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Frame {
    /// Reads a message and checks every value in it.
    pub fn parse(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() > MAX_FRAME {
            return Err(WireError::Invalid);
        }
        let mut frame: Self = serde_json::from_slice(bytes).map_err(|_| WireError::Invalid)?;
        let ok = match &mut frame {
            // The other version may have other names and tokens: only its number is read.
            Self::Hello { proto, .. } if *proto != PROTO => true,
            Self::Hello { name, ask, .. } => match text::name(name) {
                Some(clean) => {
                    *name = clean;
                    ask.as_deref().is_none_or(|a| hex(a, TOKEN_LEN * 2))
                }
                None => false,
            },
            Self::Friend { world } => world.as_ref().is_none_or(World::is_valid),
            Self::Invite { id, world, .. } => hex(id, ID_HEX) && world.is_valid(),
            Self::Gone { id } | Self::Join { id } | Self::Decline { id } => hex(id, ID_HEX),
            Self::Come { id, domain } => hex(id, ID_HEX) && text::e4mc_domain(domain),
            Self::Unknown => true,
        };
        if ok {
            Ok(frame)
        } else {
            Err(WireError::Invalid)
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let body = serde_json::to_vec(self).expect("a message has no maps or floats");
        debug_assert!(body.len() <= MAX_FRAME, "{} bytes", body.len());
        let mut out = (body.len() as u16).to_be_bytes().to_vec();
        out.extend(body);
        out
    }
}

pub async fn send(stream: &mut SendStream, frame: &Frame) -> Result<(), WireError> {
    stream
        .write_all(&frame.bytes())
        .await
        .map_err(|_| WireError::Closed)
}

/// Waits for a message. Nothing is reserved for one longer than [`MAX_FRAME`].
pub async fn receive(stream: &mut RecvStream) -> Result<Frame, WireError> {
    let mut len = [0; 2];
    stream
        .read_exact(&mut len)
        .await
        .map_err(|_| WireError::Closed)?;
    let len = usize::from(u16::from_be_bytes(len));
    if len > MAX_FRAME {
        return Err(WireError::Invalid);
    }
    let mut body = vec![0; len];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|_| WireError::Closed)?;
    Frame::parse(&body)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn world() -> World {
        World {
            mc: "26.3".into(),
            loader: "fabric".into(),
            loader_version: Some("0.19.3".into()),
            mods: 4,
        }
    }

    #[test]
    fn every_message_comes_back_the_same() {
        let long = World {
            mc: "9".repeat(40),
            loader: "neoforge".into(),
            loader_version: Some("9".repeat(40)),
            mods: u16::MAX,
        };
        for f in [
            Frame::Hello {
                proto: PROTO,
                name: "ひ".repeat(24),
                boot: u64::MAX,
                ask: Some("ab".repeat(16)),
            },
            Frame::Friend { world: None },
            Frame::Friend {
                world: Some(world()),
            },
            Frame::Invite {
                id: ID.into(),
                secs: 600,
                world: long,
            },
            Frame::Gone { id: ID.into() },
            Frame::Join { id: ID.into() },
            Frame::Come {
                id: ID.into(),
                domain: "brave-otter.cl.e4mc.link".into(),
            },
            Frame::Decline { id: ID.into() },
        ] {
            let bytes = f.bytes();
            assert!(bytes.len() < MAX_FRAME / 2, "{f:?}");
            assert_eq!(Frame::parse(&bytes[2..]).unwrap(), f);
        }
    }

    #[test]
    fn a_later_version_is_not_an_error() {
        let hello =
            Frame::parse(br#"{"t":"hello","proto":7,"name":"\u202e","ask":"new"}"#).unwrap();
        assert!(matches!(hello, Frame::Hello { proto: 7, .. }));
        assert_eq!(
            Frame::parse(br#"{"t":"wave","hand":"left"}"#).unwrap(),
            Frame::Unknown
        );
        let more = Frame::parse(
            br#"{"t":"friend","world":{"mc":"26.3","loader":"fabric","seed":1},"mood":2}"#,
        );
        assert!(matches!(more, Ok(Frame::Friend { world: Some(_) })));
    }

    #[test]
    fn invalid_values_are_refused() {
        for body in [
            r#""#,
            r#"[]"#,
            r#"{}"#,
            r#"{"t":"hello"}"#,
            r#"{"t":"hello","proto":1,"name":""}"#,
            r#"{"t":"hello","proto":1,"name":"Ana","ask":"zz"}"#,
            r#"{"t":"hello","proto":1,"name":"Ana\u202e"}"#,
            r#"{"t":"hello","proto":1,"name":"abcdefghijklmnopqrstuvwxy"}"#,
            r#"{"t":"friend","world":{"mc":"../..","loader":"fabric"}}"#,
            r#"{"t":"friend","world":{"mc":"26.3","loader":"bedrock"}}"#,
            r#"{"t":"friend","world":{"mc":"26.3","loader":"fabric","mods":-1}}"#,
            r#"{"t":"join","id":"x"}"#,
            r#"{"t":"join","id":"0123456789ABCDEF0123456789ABCDEF"}"#,
            r#"{"t":"come","id":"0123456789abcdef0123456789abcdef","domain":"evil.example"}"#,
        ] {
            assert!(Frame::parse(body.as_bytes()).is_err(), "{body}");
        }
        assert!(Frame::parse(&vec![b' '; MAX_FRAME + 1]).is_err());
    }

    proptest! {
        #[test]
        fn any_bytes_are_read_without_panicking(b in proptest::collection::vec(any::<u8>(), 0..300)) {
            let _ = Frame::parse(&b);
        }
    }
}
