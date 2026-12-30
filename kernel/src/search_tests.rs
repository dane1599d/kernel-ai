//! `test=search-index` (S3b; ADR 0013 §4): the search service, run by the
//! `index` agent ([`kabi::plan::INDEX`]), on a disk with no embedder.
//!
//! 1. `search` comes up with a new index on the `index` volume, and `status`
//!    says it is keyword only: there is no file in `/embedder`.
//! 2. A file written in `/home/user` is in the index at a later walk (`status`
//!    counts it), and one trashed leaves it: forgetting reaches the index.
//! 3. `search`'s table holds no `NetDest` and no `Dir` on `/system/state` or
//!    the `memory` volume: it reaches neither the network nor memory. Its
//!    home folder's `Dir` reads and lists alone: no write, create or delete.
//! 4. Its line's `test.lease_probe=200` times 200 lease checks from ring 3 against
//!    llm, which runs with no model (a lease needs none); the line is on the
//!    console for the host.

use crate::files_tests::ask;
use crate::{handle, ipc, log, process, threads};
use alloc::format;
use alloc::string::String;
use fsproto::{How, Reply, Request};
use kabi::fs::{Badge, HOME_USER, SYSTEM_STATE};
use kabi::handle::{Kind, Rights};

/// How long `search` gets to come up, and a walk to see a change.
const WAIT_MS: u64 = 120_000;
const POLL_MS: u64 = 250;
const FILE: &str = "lighthouse.txt";
const TEXT: &[u8] = b"the lighthouse keeper's ledger lists the storms of the winter";

/// The case's plan line: the shipped line with the lease probe.
pub fn plan_line() -> String {
    format!("{} test.lease_probe=200", kabi::plan::INDEX)
}

/// `search`'s status line, from the `index` service.
fn status() -> Result<String, &'static str> {
    let reply = ipc::call("index", b"status", 10_000)
        .map_err(|_| "search-index: search did not answer status")?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Waits until `status` starts with `want`, for [`WAIT_MS`] by the clock
/// (each ask may block for its own timeout): the line it said last.
fn until(want: &str, why: &'static str) -> Result<String, &'static str> {
    let mut said = String::new();
    let deadline = crate::hpet::nanos() + WAIT_MS * 1_000_000;
    while crate::hpet::nanos() < deadline {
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

    // A process is named for its line, not its program.
    let line = kabi::plan::INDEX.split(' ').next().unwrap_or_default();
    let running = process::named(line);
    let [(pid, _)] = running.as_slice() else {
        return Err("search-index: not one index process");
    };
    let slot = process::slot_of_pid(*pid).ok_or("search-index: search has no slot")?;
    if handle::holds(slot, Kind::NetDest, Rights::empty()) {
        return Err("search-index: search holds a NetDest");
    }
    let dirs = handle::with(slot, |h| {
        h.table
            .iter()
            .filter(|(_, e)| e.kind == Kind::Dir)
            .map(|(_, e)| (e.badge, e.rights))
            .collect::<alloc::vec::Vec<_>>()
    })
    .map_err(|_| "search-index: search has no handle table")?;
    let memory = |badge: u64| Badge::parse(badge).volume == kabi::fs::MEMORY;
    if dirs
        .iter()
        .any(|&(badge, _)| badge == SYSTEM_STATE || memory(badge))
    {
        return Err("search-index: search holds /system/state or the memory volume");
    }
    log!("search-index: search holds no NetDest and no route to state or the memory volume");
    let home: alloc::vec::Vec<Rights> = dirs
        .iter()
        .filter(|&&(badge, _)| badge == HOME_USER)
        .map(|&(_, rights)| rights)
        .collect();
    let writes = Rights::WRITE | Rights::CREATE | Rights::DELETE;
    if home.is_empty()
        || home
            .iter()
            .any(|r| r.intersects(writes) || !r.contains(Rights::READ))
    {
        log!("search-index: home Dir rights {home:?}");
        return Err("search-index: search's home folder is not read only");
    }
    log!("search-index: search's home folder reads and lists alone");
    log!("search-index: keyword only with no embedder, a file in and out of the index, no NetDest");
    Ok(())
}
