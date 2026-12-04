//! `test=search-index` (S3b; ADR 0013 §4): the search service, run by the
//! `index` agent ([`kabi::plan::INDEX`]), on a disk with no embedder.
//!
//! 1. `search` comes up with a new index on the `index` volume, and `status`
//!    says it is keyword only: there is no file in `/embedder`.
//! 2. A file written in `/home/user` is in the index at a later walk (`status`
//!    counts it), and one trashed leaves it: forgetting reaches the index.
//! 3. `search`'s table holds no `NetDest`, and its line no `state`: it reaches
//!    neither the network nor the `memory` volume.
//! 4. Its line's `lease_probe=200` times 200 lease checks from ring 3 against
//!    llm, which runs with no model (a lease needs none); the line is on the
//!    console for the host.

use crate::files_tests::ask;
use crate::{handle, ipc, log, process, threads};
use alloc::format;
use alloc::string::String;
use fsproto::{How, Reply, Request};
use kabi::fs::HOME_USER;
use kabi::handle::{Kind, Rights};

/// How long `search` gets to come up, and a walk to see a change.
const WAIT_MS: u64 = 120_000;
const POLL_MS: u64 = 250;
const FILE: &str = "lighthouse.txt";
const TEXT: &[u8] = b"the lighthouse keeper's ledger lists the storms of the winter";

/// The case's plan line: the shipped line with the lease probe.
pub fn plan_line() -> String {
    format!("{} lease_probe=200", kabi::plan::INDEX)
}

/// `search`'s status line, from the `index` service.
fn status() -> Result<String, &'static str> {
    let reply = ipc::call("index", b"status", 10_000)
        .map_err(|_| "search-index: search did not answer status")?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Waits until `status` starts with `want`: the line it said last.
fn until(want: &str, why: &'static str) -> Result<String, &'static str> {
    let mut said = String::new();
    for _ in 0..WAIT_MS / POLL_MS {
        if let Ok(now) = status() {
            if now.starts_with(want) {
                return Ok(now);
            }
            said = now;
        }
        threads::sleep_ms(POLL_MS);
    }
    log!("search-index: status said: {said}");
    Err(why)
}

pub fn check() -> Result<(), &'static str> {
    let up = until(
        "ok keyword-only files 0 ",
        "search-index: search never said it was keyword only",
    )?;
    log!("search-index: status with no embedder: {up}");

    let made = ask(
        HOME_USER,
        Request::Open {
            path: FILE.into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how: How::CreateFile,
        },
    )?;
    let Reply::Opened(_, file) = made else {
        return Err("search-index: fs did not make the file");
    };
    let wrote = ask(
        file,
        Request::Write {
            off: 0,
            data: TEXT.into(),
        },
    )?;
    if wrote != Reply::Done {
        return Err("search-index: fs did not write the file");
    }
    let indexed = until(
        "ok keyword-only files 1 ",
        "search-index: a file written was never indexed",
    )?;
    log!("search-index: a file written is indexed: {indexed}");
    let trashed = ask(HOME_USER, Request::Trash { name: FILE.into() })?;
    if trashed != Reply::Done {
        return Err("search-index: fs did not trash the file");
    }
    let gone = until(
        "ok keyword-only files 0 ",
        "search-index: a file trashed stayed in the index",
    )?;
    log!("search-index: a file trashed left the index: {gone}");

    let running = process::named("search");
    let [(pid, _)] = running.as_slice() else {
        return Err("search-index: not one search process");
    };
    let slot = process::slot_of_pid(*pid).ok_or("search-index: search has no slot")?;
    if handle::holds(slot, Kind::NetDest, Rights::empty()) {
        return Err("search-index: search holds a NetDest");
    }
    if kabi::plan::INDEX.contains("netdest") || kabi::plan::INDEX.contains("state") {
        return Err("search-index: search's line names the network or the memory volume");
    }
    log!("search-index: search holds no NetDest and no route to the memory volume");
    log!("search-index: keyword only with no embedder, a file in and out of the index, no NetDest");
    Ok(())
}
