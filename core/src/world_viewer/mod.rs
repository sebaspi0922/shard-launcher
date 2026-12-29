//! "View in 3D": serves a world to a page in this PC's browser, that draws it.
//!
//! Nothing leaves the PC and nothing is written in the world. The server listens on `127.0.0.1`
//! only while somebody looks at a world (`server`), and it only gives what the page needs: its own
//! files (`page`), a summary of the world (`save`) and the region files, one by one.

mod http;
mod save;
mod server;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;

use crate::fsutil::blocking;
use crate::launcher::Core;
use crate::{Error, Result};

pub(crate) use server::Server;

/// The texts that the page shows, already in the person's language.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ViewerTexts {
    /// Code of the language, such as `es`.
    pub language: String,
    pub texts: BTreeMap<String, String>,
}

/// Where the browser finds the world. It has the key that opens it, so `Debug` does not show it:
/// it must not reach a log or an error.
#[derive(Clone, PartialEq, Eq)]
pub struct ViewerAddress(String);

impl ViewerAddress {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ViewerAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ViewerAddress(..)")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WorldViewError {
    /// Nothing of the overworld was saved yet.
    #[error("the world has no saved chunks")]
    NoChunks,
    /// From before 1.13, that saved the blocks in another way.
    #[error("the world is from before Minecraft 1.13")]
    TooOld,
    #[error(transparent)]
    Other(#[from] Error),
}

impl Core {
    /// Starts to serve a world and says where to look at it. Each time is a new address; the
    /// server is one for all, and it goes away by itself some minutes after the last page closes.
    pub async fn open_world_viewer(
        &self,
        instance_id: &str,
        folder: &str,
        texts: ViewerTexts,
    ) -> Result<ViewerAddress, WorldViewError> {
        let dir = self.world_dir(instance_id, folder).await?;
        let folder = folder.to_owned();
        let save = blocking(move || Ok(save::Save::open(&dir, &folder, &texts))).await??;
        let address = self
            .inner
            .world_viewer
            .serve(save)
            .map_err(|e| Error::InvalidInput(format!("no local port could be opened: {e}")))?;
        Ok(ViewerAddress(address))
    }
}
