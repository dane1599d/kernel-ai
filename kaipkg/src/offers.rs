//! The agents a mirror offers (P4b), as `pkg` holds them between the listing
//! and an install: each one's bytes, fetched once and pinned by
//! [`crate::mirror::pin_agent`] under metadata verified then, and checked as
//! an agent by the caller before it is held. An install takes the held bytes
//! and no others, so a listing swapped after the person's card asked changes
//! nothing; nothing is fetched again.
//!
//! Held in memory alone: an offer dies with `pkg`, is never written to the
//! store until it installs, and goes once it is taken, whether its install
//! then succeeds or not.

use crate::Sha;
use crate::index::Index;
use crate::resolve::Entry;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The most offers held at once.
pub const MAX_OFFERS: usize = 4;

/// One agent offered: its index entry, its resolve entry and its bytes.
#[derive(Clone, Debug)]
pub struct Offer {
    pub index: Index,
    pub entry: Entry,
    pub bytes: Vec<u8>,
}

/// The offers held, at most [`MAX_OFFERS`] and `max_bytes` of bytes in all.
#[derive(Debug)]
pub struct Offers {
    held: Vec<Offer>,
    max_bytes: u64,
}

impl Offers {
    pub const fn new(max_bytes: u64) -> Self {
        Offers {
            held: Vec::new(),
            max_bytes,
        }
    }

    /// Holds `offer`, or says why not: a name held already, or past either cap.
    pub fn hold(&mut self, offer: Offer) -> Result<(), String> {
        let name = &offer.index.name;
        if self.get(name).is_some() {
            return Err(format!("an agent called {name} is offered already"));
        }
        if self.held.len() >= MAX_OFFERS {
            return Err(format!("{MAX_OFFERS} agents are offered already"));
        }
        let bytes = self.bytes() + offer.bytes.len() as u64;
        if bytes > self.max_bytes {
            return Err(format!(
                "its bytes would take the offers past {} bytes",
                self.max_bytes
            ));
        }
        self.held.push(offer);
        Ok(())
    }

    /// Agent `name`'s offer, held.
    pub fn get(&self, name: &str) -> Option<&Offer> {
        self.held.iter().find(|o| o.index.name == name)
    }

    /// Agent `name`'s offer, no longer held: its bytes when they are `sha`'s,
    /// else why not. Either way it is gone.
    pub fn take(&mut self, name: &str, sha: &Sha) -> Result<Offer, String> {
        let at = self
            .held
            .iter()
            .position(|o| o.index.name == name)
            .ok_or_else(|| format!("no agent called {name} is offered"))?;
        let offer = self.held.remove(at);
        match crate::sha256(&offer.bytes) == *sha && offer.index.sha == *sha {
            true => Ok(offer),
            false => Err(format!("{name} was offered at another sha256")),
        }
    }

    /// Each offer's index entry, for the catalogue.
    pub fn indexes(&self) -> Vec<Index> {
        self.held.iter().map(|o| o.index.clone()).collect()
    }

    /// The bytes held in all.
    pub fn bytes(&self) -> u64 {
        self.held.iter().map(|o| o.bytes.len() as u64).sum()
    }
}
