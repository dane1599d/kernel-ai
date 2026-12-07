//! `search`, run by the built-in agent `index` (ADR 0013 §4; S3b of
//! `docs/plans/agents-os.md`): it walks `/home/user` with kaifs's
//! `changes(since)`, cuts each text into chunks and keeps them in
//! `kai-index 1` on the `index` volume, with `searchcore` deciding everything
//! but the OS parts here.
//!
//! - **Its handles.** FILES's `/home/user`, `dir=index`'s root of the `index`
//!   volume and `dir=embedder`'s `/embedder` on `models`, read only; one route,
//!   to llm, badged `index`. No `NetDest`, and no route to the `memory` volume:
//!   its line holds neither `netdest=` nor `state` (`kabi::plan::INDEX`).
//! - **The embedder.** Mapped only once its SHA-256 is the pin's, and only
//!   under llm's lease, a block at a time (`searchcore::Leased`). With no file
//!   in `/embedder` the index is keyword only, and `status` says so; once one
//!   comes the index is rebuilt for it, never read. It is unmapped after 5
//!   idle minutes. The version hashed and found to be the pin is kept on the
//!   `index` volume, so a restart opens the index for it at once.
//! - **Forgetting.** A file deleted, trashed or moved out of the home folder
//!   leaves the index at the next walk.
//! - **What it serves.** `status`, one line ([`searchcore::Search::status`]),
//!   and `search 1` queries ([`searchcore::text`]), each with the caller's own
//!   `Dir` moved with it: only files under that `Dir` are ranked, and each hit
//!   is checked through it before it is sent ([`access`]). A query with no
//!   `Dir`, or one search cannot root under the home folder, finds nothing.

#![no_std]
#![no_main]

extern crate alloc;

mod access;
mod files;
mod lease;
mod model;
mod store;

use alloc::string::String;
use kabi::handle::{Handle, HandleInfo, Kind, MAX_STARTUP, RecvInfo, Rights};
use model::Embedders;
use searchcore::{Opened, Search, Walked};
use semindex::Scope;
use user::{arg, args, println, sys};

user::entry!(main);

/// How often `changes(since)` is asked.
const WALK_MS: u64 = 2_000;
/// How long a wait for a request lasts.
const RECV_MS: u64 = 200;
/// How long a wait for a request lasts while the embedder is being hashed.
const HASH_RECV_MS: u64 = 5;
/// How long a walk that failed waits before the next.
const BACKOFF_MS: u64 = 10_000;

type Service = Search<files::Home, store::Volume, Embedders>;

/// The startup `Dir`s: FILES's home folder first, then `dir=index+embedder` in
/// the line's order.
fn dirs() -> [Option<Handle>; 3] {
    let mut handles = [HandleInfo::default(); MAX_STARTUP];
    let count = sys::startup(&mut handles).unwrap_or(0);
    let mut dirs = handles[..count.min(MAX_STARTUP)]
        .iter()
        .filter(|h| h.kind() == Some(Kind::Dir))
        .map(|h| Handle(h.handle));
    [dirs.next(), dirs.next(), dirs.next()]
}

fn open(home: Handle, index: Handle, models: Embedders) -> Result<Service, String> {
    let (search, opened) = Search::open(
        files::Home::new(home),
        store::Volume::new(index),
        models,
        Scope::new(),
    )?;
    let how = match opened {
        Opened::New => String::from("a new index"),
        Opened::Read { torn } => alloc::format!("the index (torn: {torn})"),
        Opened::Rebuilt(why) => alloc::format!("a rebuilt index ({})", why.why()),
    };
    println!("search: opened {how}; {}", search.status());
    Ok(search)
}

/// A `search 1` query from a caller who moved its `Dir` with it: `fs` says
/// which folder that is, and the query is ranked over it and each hit checked
/// through it ([`access`]). The `Dir` is closed once it is answered, as is
/// anything else that came.
fn query(search: &mut Service, text: &[u8], moved: &[Handle], home: Handle) -> String {
    let refused = |why: &str| searchcore::text::Reply::Err(String::from(why)).encode();
    let Some(text) = core::str::from_utf8(text)
        .ok()
        .filter(|t| searchcore::text::Request::parse(t).is_some())
    else {
        drop(
            moved
                .iter()
                .map(|&h| access::Held(h))
                .collect::<alloc::vec::Vec<_>>(),
        );
        return refused("not a search 1 request");
    };
    match access::Caller::from(moved, home) {
        Ok(mut caller) => search.query(text, sys::time_ns(), &mut caller),
        Err(why) => refused(&why),
    }
}

// A reply is cut to one message, so the caller never gets TooBig.
const _: () = assert!(searchcore::text::MAX_REPLY <= kabi::MAX_MESSAGE);

fn main() -> i32 {
    println!("up; search");
    let started = args();
    // A test boot's word alone (`kabi::plan::test_args`).
    if let Some(checks) = arg(&started, "test.lease_probe").and_then(|n| n.parse().ok()) {
        lease::probe(checks);
    }
    let [Some(home), Some(index), embedder] = dirs() else {
        println!("search: no home folder or index volume; nothing to index");
        return 1;
    };
    // FILES's home folder comes with every right a folder's handle has;
    // search only reads it, so it keeps READ and ENUMERATE alone, before the
    // first file is read.
    let Ok(home) = sys::handle_replace(home, Rights::READ | Rights::ENUMERATE) else {
        println!("search: the home folder's rights could not be narrowed");
        return 1;
    };
    let mut search = match open(home, index, Embedders::new(embedder, index)) {
        Ok(search) => search,
        Err(why) => {
            println!("search: the index did not open: {why}");
            return 1;
        }
    };
    let mut request = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let mut next_walk = 0;
    loop {
        // While the embedder is hashed a slice a turn, a request is waited for
        // briefly: the slices are most of the turn, not a fifth of it.
        let wait = if search.models_mut().hashing() {
            HASH_RECV_MS
        } else {
            RECV_MS
        };
        let mut info = RecvInfo::default();
        if let Ok(len) = sys::recv_h(&mut request, wait, &mut info) {
            let count = (info.handle_count as usize).min(info.handles.len());
            let moved: alloc::vec::Vec<Handle> =
                info.handles[..count].iter().map(|&h| Handle(h)).collect();
            let reply = match &request[..len.min(request.len())] {
                b"status" => {
                    drop(
                        moved
                            .into_iter()
                            .map(access::Held)
                            .collect::<alloc::vec::Vec<_>>(),
                    );
                    search.status()
                }
                text => query(&mut search, text, &moved, home),
            };
            let _ = sys::svc_reply(reply.as_bytes());
        }
        let now = sys::time_ns();
        if search.idle(now) {
            println!("search: the embedder went unused for 5 minutes; unmapped");
        }
        // The embedder's hash goes on a slice a turn, between requests.
        let hashing = search.models_mut().hashing();
        if now < next_walk && !hashing {
            continue;
        }
        if !hashing {
            next_walk = now + WALK_MS * 1_000_000;
        }
        // The embedder came, went or was let in: the index is rebuilt for
        // what is there. When `fs` cannot say, nothing changes.
        let embeds = search.index().header.embedder.is_some();
        let usable = match search.models_mut().present() {
            Ok(Some(version)) => search.models_mut().usable(version, embeds),
            Ok(None) => Some(false),
            Err(_) => None,
        };
        // Its hash is not done: nothing changes, and the walk waits.
        if search.models_mut().hashing() {
            continue;
        }
        if usable.is_some_and(|usable| usable != embeds) {
            let models = core::mem::take(search.models_mut());
            match open(home, index, models) {
                Ok(again) => search = again,
                Err(why) => {
                    // The cache went with the failed open: it is made again.
                    *search.models_mut() = Embedders::new(embedder, index);
                    println!("search: the index did not reopen: {why}");
                }
            }
        }
        match search.walk(now) {
            Ok(Walked::Indexed {
                files,
                removed,
                skipped,
                failed,
                gave_up,
                unindexed,
                say_full,
                generation,
            }) => {
                if files + removed + skipped + failed + gave_up.len() > 0 {
                    println!(
                        "search: indexed {files}, removed {removed}, skipped {skipped}, failed {failed}, gave up {}; complete to {generation}; {}",
                        gave_up.len(),
                        search.status()
                    );
                }
                // Once, when the index first has no room: not at every pass.
                if say_full {
                    println!(
                        "search: the index is full: {unindexed} files are not indexed and not searchable until room is made"
                    );
                }
            }
            Ok(Walked::NoRoom) => {}
            Ok(Walked::HeldBack { generation }) => {
                println!(
                    "search: llm's lease was held back; complete to {generation}; the rest later"
                )
            }
            Err(why) => {
                println!("search: a walk failed: {why}");
                next_walk = now + BACKOFF_MS * 1_000_000;
            }
        }
    }
}
