//! `search`'s embedding model, downloaded as a model is (`models download
//! <id>`, `download.rs`) but kept apart. The signed `models` role lists it
//! under `custom.kai.kind` `embedder` (`kaipkg::models`), which holds it out of
//! the chat models: the model manager does not list, offer or switch to it.
//! Asked for by name, once, through the same ask the shell shows for a model,
//! it is fetched, checked against its signed chunk list and the whole file's
//! SHA-256, and copied into the `models` volume's `embedder/` folder
//! (`fs`'s `SealedBegin` name `embedder/<sha256>.gguf`), where `search` finds
//! it. Until then `search` stays by keyword alone.

use crate::folders;
use crate::models::{BootRepo, Lists};
use alloc::string::String;
use alloc::vec::Vec;
use comp_models::{Signed, Store, Stored};
use kabi::handle::Handle;
use modelchan::fetch;

/// What a request names: the role's chat models, or its embedders.
pub struct Pick {
    pub signed: Vec<Signed>,
    pub lists: Lists,
    pub embedder: bool,
}

/// The targets `id` is looked up in: the chat models first, and when none is
/// named `id`, the role's embedders (from the same signed role). An `id` that
/// neither names gets the chat models, whose refusal says the role has none.
pub fn pick(chat: (Vec<Signed>, Lists), id: &str) -> Result<Pick, String> {
    let (signed, lists) = chat;
    let own = |signed, lists| Pick {
        signed,
        lists,
        embedder: false,
    };
    if signed.iter().any(|t| t.id == id) {
        return Ok(own(signed, lists));
    }
    let checked = kaipkg::models::check(&mut BootRepo)?;
    if !checked.embedders.iter().any(|m| m.id == id) {
        return Ok(own(signed, lists));
    }
    let embedders = checked.embedders.into_iter().map(|m| Signed {
        id: m.id,
        name: m.name,
        length: m.length,
        sha256: m.sha256,
        licence: m.licence,
        source: m.source,
    });
    Ok(Pick {
        signed: embedders.collect(),
        lists: checked.chunks,
        embedder: true,
    })
}

/// What the store holds of `signed`'s embedders: each one already in
/// `embedder/`, which a download must not fetch again.
pub fn store(store: Handle, signed: &[Signed]) -> Result<Store, String> {
    let mut blobs = Vec::new();
    for target in signed {
        let name = fetch::embedder_name(&target.sha256);
        if let Some(length) = folders::size(store, &name)? {
            blobs.push(Stored {
                sha256: target.sha256,
                length,
            });
        }
    }
    Ok(Store {
        blobs,
        ..Store::default()
    })
}
