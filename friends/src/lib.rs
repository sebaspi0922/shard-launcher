//! LAB PROTOTYPE, not an accepted feature. Friends without accounts, e-mail or a server of ours
//! (docs/direction.md, "How should Shard help friends play together?").
//!
//! Each computer has a key; a friend is another computer's key that both people accepted. Two
//! open copies of Shard connect to each other with iroh, encrypted from one to the other, and
//! say whether a world is open. An invitation is a question: the address of the world only
//! travels after the friend accepts, and Minecraft still decides who gets in.
//!
//! This crate knows nothing about the launcher, its window or the keyring. Whatever arrives from
//! another computer is checked in [`wire`] and [`text`] before anything else sees it, and it
//! never opens anything: the caller does, when the person says yes.

pub mod book;
pub mod code;
mod limit;
pub mod node;
pub mod text;
pub mod wire;

pub use book::{Book, Person};
pub use code::{Address, Code, Link, ParseError};
pub use iroh::address_lookup::MemoryLookup;
pub use iroh::{EndpointId as PeerId, SecretKey};
pub use node::{
    Error, Event, Friend, Hosting, InviteState, Net, Node, Options, Outcome, Presence, Received,
    Relays, Service, Share, Snapshot, Timing,
};
pub use wire::World;

/// A new key for this computer.
pub fn new_key() -> [u8; 32] {
    SecretKey::generate().to_bytes()
}
