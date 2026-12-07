//! `test=search-files` (S3c; ADR 0013 §4): the search service's queries, each
//! ranked over the caller's own `Dir` and checked through it, with
//! `searchcheck` as the ring-3 caller ([`kabi::plan::INDEX`] and a route to it).
//!
//! 1. `searchcheck` writes the same words into `notes/` and `private/`; its home
//!    folder's `Dir` finds both once a walk has indexed them.
//! 2. A `Dir` for `notes/` alone finds the note and never the private file: a
//!    folder the caller has no route to never appears.
//! 3. A query with no `Dir`, a `File`, or a `Dir` that cannot read or list
//!    finds nothing.
//!
//! Its lines are on the console for the host; the kernel's half waits for the
//! marker it leaves once all passed, then logs the pages `index` holds,
//! keyword only with no embedder mapped: what it needs at boot, part of its
//! line's sizing in the system's lines ([`kabi::plan::INDEX`]).

use crate::files_tests::ask;
use crate::{log, metrics, threads};
use alloc::format;
use alloc::string::String;
use fsproto::{How, Reply, Request};
use kabi::fs::HOME_USER;

/// How long the walk and the queries get.
const WAIT_MS: u64 = 180_000;
const POLL_MS: u64 = 500;
/// The marker `searchcheck` leaves once every step passed.
const DONE: &str = "searchcheck.ok";

/// The case's plan lines: the shipped `index` line, then `searchcheck` with
/// FILES and a route to it.
pub fn plan_lines() -> String {
    format!(
        "{}\nsearchcheck caps=files+call uses=index stack_pages=64",
        kabi::plan::INDEX
    )
}

pub fn check() -> Result<(), &'static str> {
    let deadline = crate::hpet::nanos() + WAIT_MS * 1_000_000;
    while crate::hpet::nanos() < deadline {
        let marked = ask(
            HOME_USER,
            Request::Open {
                path: DONE.into(),
                rights: kabi::handle::Rights::READ.bits(),
                how: How::Existing,
            },
        );
        if matches!(marked, Ok(Reply::Opened(..))) {
            log!(
                "search-files: each query ranked over the caller's own Dir and checked through it"
            );
            let m = metrics::snapshot();
            let index = m.processes[..(m.process_count as usize).min(m.processes.len())]
                .iter()
                .find(|p| p.name() == "index")
                .map(|p| p.pages);
            match index {
                Some(pages) => log!("search-files: index holds {pages} pages, keyword only"),
                None => return Err("search-files: index is not in METRICS"),
            }
            return Ok(());
        }
        threads::sleep_ms(POLL_MS);
    }
    Err("search-files: searchcheck never finished")
}
