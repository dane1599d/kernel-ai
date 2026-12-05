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
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use comp_models::{Sha256, Signed, Store, Stored, hex};
use fsproto::{Reply, Request};
use kabi::handle::Handle;
use modelchan::fetch;
use user::println;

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

/// What the `model-download` case checks of the embedder `id` it downloaded:
/// the role's target is a file of `embedder/` named by its SHA-256, the
/// length the role signs, and none of the list of models, which `models`
/// answers, names it or holds a blob with that SHA-256.
pub fn stored_apart(store: Handle, listed: &str, id: &str) -> Result<(), String> {
    let picked = pick((Vec::new(), Vec::new()), id)?;
    let target = picked
        .signed
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| format!("the role signs no embedder {id}"))?;
    let name = fetch::embedder_name(&target.sha256);
    match folders::size(store, &name)? {
        Some(length) if length == target.length => {}
        other => return Err(format!("{name} holds {other:?}, not {}", target.length)),
    }
    let models = modelchan::listing::parse(listed)?;
    let held = models.store.blobs.iter().any(|b| b.sha256 == target.sha256);
    match models.find(id).is_none() && !held {
        true => Ok(()),
        false => Err(format!("the list of models has {id}")),
    }
}

/// `ok downloading <id> <length> <host>` for a model; for an embedder the
/// SHA-256 follows, which the shell logs as the undo's: `models remove <sha>`
/// stops the download, or removes the file once it is stored.
pub fn downloading(target: &Signed, host: &str, embedder: bool) -> String {
    let base = format!("ok downloading {} {} {host}", target.id, target.length);
    match embedder {
        true => format!("{base} {}", hex(&target.sha256)),
        false => base,
    }
}

/// `models remove <sha>` when no root blob has it: the embedder with that
/// SHA-256 leaves `embedder/`, or `Err` that it is not in the store.
pub fn remove(store: Handle, sha256: &Sha256) -> Result<String, String> {
    let name = fetch::embedder_name(sha256);
    match folders::ask(store, &Request::SealedRemove { name: name.clone() })? {
        (Reply::Done, _) => {
            println!("updated: {name} removed from the store");
            Ok(String::from("ok removed"))
        }
        (Reply::Failed(fsproto::Error::NotFound), _) => {
            Err(String::from("that model is not in the store"))
        }
        other => Err(format!("the store: {other:?}")),
    }
}
