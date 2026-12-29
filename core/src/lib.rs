//! Launcher core: accounts, instances, downloads and launching.
//! Design in `docs/arquitectura.md`; the CLI is in `src/bin/shard.rs`.

pub mod accounts;
pub mod auth;
pub mod backup;
pub mod bedrock;
pub mod content;
pub mod doctor;
pub mod download;
pub mod engines;
pub mod error;
pub mod events;
mod file_lock;
pub mod fsutil;
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod fuzz_hooks;
pub mod horizon;
pub mod hosting;
pub mod import;
pub mod install;
pub mod instance;
pub mod java;
#[cfg(any(test, fuzzing))]
mod json_red;
pub mod lan;
pub mod languages;
pub mod launch;
pub mod launcher;
pub mod loader;
mod log4j;
pub mod logs;
pub mod meta;
mod nbt;
pub mod net;
pub mod notice;
pub mod paths;
#[cfg(test)]
mod proptest_util;
mod restos;
pub mod secrets;
pub mod servers;
pub mod sessions;
pub mod settings;
#[cfg(test)]
mod testutil;
pub mod update;
pub mod world;
pub mod world_viewer;

pub use error::{Error, Result};
pub use launcher::{Core, Options};
