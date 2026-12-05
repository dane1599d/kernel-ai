//! Test client for the `search` service's queries (S3c, `test=search-files`).
//! Started with FILES and a route to `index`, it writes the same words into
//! `notes/` and `private/`, then asks `search 1` queries, each with a `Dir` of
//! its own moved with it:
//!
//! - its home folder's `Dir` finds both files, once a walk has indexed them;
//! - a `Dir` for `notes/` alone finds the note and never the private file;
//! - a query with no `Dir`, with a `File`, or with a `Dir` that cannot read or
//!   cannot list is answered `err` and finds nothing.
//!
//! Its own writes retry while `fs` answers Busy: `index` may hold `fs`'s one
//! action for a batch while this starts (S3b), and that is not a failure.
//!
//! It prints a line for each step that passed, or `searchcheck: FAIL ...`,
//! leaves `searchcheck.ok` in the home folder for the kernel's half once all
//! passed, then idles: the supervisor would restart an exited service.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use fsproto::{Error, How, Reply as FsReply, Request as FsRequest};
use kabi::handle::{Handle, Rights};
use searchcore::text::{Reply, Request};
use user::kaifs::{ask, home, open};
use user::{println, sys};

user::entry!(main);

const CALL_MS: u64 = 30_000;
/// How long a walk gets to index the two files.
const WAIT_MS: u64 = 120_000;
const POLL_MS: u64 = 500;
/// Tries of a change while another caller's action keeps `fs` Busy, as
/// search's own store retries: about 10 s in all.
const BUSY_TRIES: u32 = 500;
const BUSY_MS: u64 = 20;
/// The words both files hold; the query is two of them.
const TEXT: &[u8] = b"the lighthouse keeper's ledger lists the storms of the winter";
const QUERY: &str = "lighthouse ledger";
const NOTE: &str = "notes/lighthouse.txt";
const PRIVATE: &str = "private/lighthouse.txt";
/// The marker the kernel's half waits for.
pub const DONE: &str = "searchcheck.ok";

fn main() -> i32 {
    if let Err(why) = run() {
        println!("searchcheck: FAIL {why}");
    }
    loop {
        sys::sleep_ms(60_000);
    }
}

fn run() -> Result<(), String> {
    let home = home().ok_or("no Dir handle at startup")?;
    let search = user::route(0).ok_or("no route to index")?;
    let notes = folder(home, "notes")?;
    let private = folder(home, "private")?;
    write(notes, "lighthouse.txt")?;
    write(private, "lighthouse.txt")?;

    // The home folder's own Dir: both, once a walk has indexed them.
    let deadline = sys::time_ns() + WAIT_MS * 1_000_000;
    let both = loop {
        let found = paths(&query(
            search,
            &[dup(home, Rights::READ | Rights::ENUMERATE)?],
        )?)?;
        if found.len() == 2 {
            break found;
        }
        if sys::time_ns() > deadline {
            return Err(format!("the home folder's Dir found {found:?}, never both"));
        }
        sys::sleep_ms(POLL_MS);
    };
    if !both.iter().any(|p| p == NOTE) || !both.iter().any(|p| p == PRIVATE) {
        return Err(format!("the home folder's Dir found {both:?}"));
    }
    println!("searchcheck: the home folder's Dir finds both files");

    // notes/ alone: the note, never the private file.
    let seen = paths(&query(
        search,
        &[dup(notes, Rights::READ | Rights::ENUMERATE)?],
    )?)?;
    // Relative to the Dir it moved: no folder above `notes/` is named.
    if seen != ["lighthouse.txt"] {
        return Err(format!("the notes Dir found {seen:?}"));
    }
    println!("searchcheck: a Dir for notes/ finds the note and never the private file");

    // No Dir, a File, a Dir that cannot read or cannot list: refused, nothing
    // found.
    let file = open(notes, "lighthouse.txt", How::Existing, Rights::READ)?
        .ok_or("the note is not there")?;
    let listing_only = dup(notes, Rights::ENUMERATE)?;
    let reading_only = dup(notes, Rights::READ)?;
    for (what, moved) in [
        ("no Dir", Vec::new()),
        ("a File", Vec::from([dup(file, Rights::READ)?])),
        ("a Dir that cannot read", Vec::from([listing_only])),
        ("a Dir that cannot list", Vec::from([reading_only])),
    ] {
        let reply = query(search, &moved)?;
        if !matches!(Reply::parse(&reply), Some(Reply::Err(_))) {
            return Err(format!("a query with {what} was answered {reply:?}"));
        }
    }
    println!(
        "searchcheck: a query with no Dir, a File, or a Dir that cannot read or list finds nothing"
    );

    write(home, DONE)?;
    println!("searchcheck: PASS");
    Ok(())
}

/// `request` on `on`, asked again while `fs` answers Busy (another caller's
/// action is open), a bounded number of times; any other answer is returned.
fn changed(on: Handle, request: FsRequest) -> Result<(FsReply, Option<Handle>), String> {
    let mut tries = 0;
    loop {
        match ask(on, request.clone())? {
            (FsReply::Failed(Error::Busy), _) if tries < BUSY_TRIES => {
                tries += 1;
                sys::sleep_ms(BUSY_MS);
            }
            answer => return Ok(answer),
        }
    }
}

/// `name` under `dir`, opened with `rights`, or made `how` if it is not there.
fn made(dir: Handle, name: &str, how: How, rights: Rights) -> Result<Handle, String> {
    if let Some(handle) = open(dir, name, How::Existing, rights)? {
        return Ok(handle);
    }
    let request = FsRequest::Open {
        path: name.into(),
        rights: rights.bits(),
        how,
    };
    match changed(dir, request)? {
        (FsReply::Opened(..), Some(handle)) => Ok(handle),
        other => Err(format!("making {name}: {other:?}")),
    }
}

/// The folder `name` under `home`, made if it is not there.
fn folder(home: Handle, name: &str) -> Result<Handle, String> {
    let rights = Rights::READ | Rights::WRITE | Rights::ENUMERATE | Rights::CREATE | Rights::DELETE;
    made(home, name, How::Mkdir, rights)
}

/// `TEXT` in `name` under `dir`, made if it is not there.
fn write(dir: Handle, name: &str) -> Result<(), String> {
    const _: () = assert!(TEXT.len() <= fsproto::MAX_DATA);
    let file = made(dir, name, How::CreateFile, Rights::READ | Rights::WRITE)?;
    let request = FsRequest::Write {
        off: 0,
        data: TEXT.to_vec(),
    };
    let wrote = changed(file, request);
    let _ = sys::handle_close(file);
    match wrote? {
        (FsReply::Done, _) => Ok(()),
        other => Err(format!("writing {name}: {other:?}")),
    }
}

/// A copy of `handle` with `rights`, DUPLICATE and TRANSFER, to move with a
/// query: CALL_H moves only a handle that has TRANSFER (and moving takes it
/// out of this table), and search copies it, which needs DUPLICATE, to have
/// `fs` say which folder it is.
fn dup(handle: Handle, rights: Rights) -> Result<Handle, String> {
    sys::handle_dup(handle, rights | Rights::DUPLICATE | Rights::TRANSFER)
        .map_err(|e| format!("a copy of a handle: {e:?}"))
}

/// One query for [`QUERY`], moving `moved`: the reply's text.
fn query(search: Handle, moved: &[Handle]) -> Result<String, String> {
    let request = Request {
        query: String::from(QUERY),
        since_ns: None,
        folder: None,
        limit: None,
    }
    .encode();
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let (len, _) = sys::call_h(
        search,
        request.as_bytes(),
        &mut reply,
        CALL_MS,
        moved,
        &mut [],
    )
    .map_err(|e| format!("a query: {e:?}"))?;
    Ok(String::from_utf8_lossy(&reply[..len]).into_owned())
}

/// The paths a reply names, or why it named none.
fn paths(reply: &str) -> Result<Vec<String>, String> {
    // However they were found, `unchecked` included: the paths it shows.
    match Reply::parse(reply).as_ref().and_then(Reply::hits) {
        Some(hits) => Ok(hits.iter().map(|h| h.path.clone()).collect()),
        None => Err(format!("a query was answered {reply:?}")),
    }
}
