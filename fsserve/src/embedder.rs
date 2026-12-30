//! The `models` volume's `/embedder` folder ([`MODELS_EMBEDDER`], `dir=embedder`):
//! the search index's embedding model (ADR 0013 §4), read by the `index` agent
//! alone, read only. It is looked up at each call, not at mount: the folder is
//! made by whatever imports the model, which may come after `fs` started, and
//! with no folder the badge finds nothing.

use crate::Server;
use kabi::fs::MODELS;
#[cfg(doc)]
use kabi::fs::MODELS_EMBEDDER;
use kaifs::{BlockDev, ROOT};

/// The folder's name in the `models` volume's root.
pub const EMBEDDER: &str = "embedder";

impl<D: BlockDev> Server<D> {
    /// `/embedder`'s object id in `models`, or 0 when there is none.
    pub(crate) fn models_embedder(&mut self) -> u64 {
        let fs = self.fs();
        if fs.set_volume(MODELS.into()).is_err() {
            return 0;
        }
        fs.lookup(ROOT, EMBEDDER)
            .ok()
            .flatten()
            .map_or(0, |entry| entry.ino)
    }
}
