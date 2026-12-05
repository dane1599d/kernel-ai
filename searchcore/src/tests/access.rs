//! S3c and r260: a query is ranked over the folder `fs` named for the
//! caller's `Dir`, and each hit is checked through that `Dir` as the file the
//! index holds, while the limit fills.

use super::*;
use crate::access::Rooted;
use crate::search::CHECKS;
use crate::text::{MAX_REPLY, Reply};
use alloc::vec;

/// A caller's `Dir` rooted at `rooted`, which reaches the files the home
/// folder holds now (path to object), counting the checks asked of it.
struct Seen {
    rooted: Rooted,
    objects: BTreeMap<String, u64>,
    checks: usize,
}

impl Seen {
    fn new(root: &str, home: &Home) -> Self {
        Seen {
            rooted: Rooted::new(root).unwrap(),
            objects: home.objects(),
            checks: 0,
        }
    }
}

impl Access for Seen {
    fn may_read(&mut self, path: &str) -> bool {
        self.rooted.may_read(path)
    }

    fn reaches(&mut self, path: &str, object: u64) -> bool {
        self.checks += 1;
        self.rooted.may_read(path) && self.objects.get(path) == Some(&object)
    }

    fn shown<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.rooted.relative(path)
    }
}

/// The paths a reply names, as the caller sees them: relative to its `Dir`.
fn shown(reply: &str) -> Vec<String> {
    let found = Reply::parse(reply).unwrap_or_else(|| panic!("{reply:?}"));
    found
        .hits()
        .unwrap()
        .iter()
        .map(|h| h.path.clone())
        .collect()
}

fn ask_limit(query: &str, limit: usize) -> String {
    crate::text::Request {
        query: query.to_string(),
        since_ns: None,
        folder: None,
        limit: Some(limit),
    }
    .encode()
}

#[test]
fn a_root_is_clean_and_in_the_home_folder() {
    assert!(Rooted::new("/home/user").is_some());
    assert!(Rooted::new("/home/user/notes").is_some());
    assert_eq!(Rooted::under_home("").unwrap().root(), "/home/user");
    assert_eq!(Rooted::under_home("a/b").unwrap().root(), "/home/user/a/b");
    for bad in [
        "/home",
        "/home/username",
        "/system/state",
        "/home/user/",
        "/home/user/../user",
        "home/user",
        "",
    ] {
        assert_eq!(Rooted::new(bad), None, "{bad:?}");
    }
    for bad in ["../x", "a//b", "a/", "/a"] {
        assert_eq!(Rooted::under_home(bad), None, "{bad:?}");
    }
}

/// r260: a root admits whole path components only, so `/home/user/a` never
/// admits `/home/user/ab`.
#[test]
fn a_root_reads_under_itself_by_whole_components() {
    let notes = Rooted::new("/home/user/notes").unwrap();
    assert!(notes.may_read("/home/user/notes/trip.txt"));
    assert_eq!(
        notes.relative("/home/user/notes/2026/q3.txt"),
        Some("2026/q3.txt")
    );
    for not in [
        "/home/user/notes",
        "/home/user/notes2/trip.txt",
        "/home/user/trip.txt",
        "/home/user/notes/../private/x.txt",
        "/system/state/log",
    ] {
        assert!(!notes.may_read(not), "{not:?}");
        assert_eq!(notes.relative(not), None, "{not:?}");
    }
    let a = Rooted::new("/home/user/a").unwrap();
    assert!(a.may_read("/home/user/a/x.txt"));
    assert!(!a.may_read("/home/user/ab/x.txt"));
    assert!(!a.may_read("/home/user/a.txt"));
}

#[test]
fn a_query_ranks_only_what_is_under_the_root() {
    let mut home = Home::default();
    home.write("/home/user/private/plan.txt", "lisbon lisbon lisbon hotel");
    home.write("/home/user/notes/trip.txt", "a short trip to lisbon");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let mut notes = Seen::new("/home/user/notes", search.files_mut());
    let seen = search.query(&ask("lisbon hotel"), 0, &mut notes);
    // Relative to the caller's `Dir`: no folder above `notes/` is named.
    assert_eq!(shown(&seen), ["trip.txt"]);
    let mut all = Seen::new("/home/user", search.files_mut());
    assert_eq!(
        shown(&search.query(&ask("lisbon hotel"), 0, &mut all)).len(),
        2
    );
}

/// r260 item 4: a folder renamed and a new one made with its old name: the
/// index, not walked since, still holds the old file at the old path. A `Dir`
/// for the new folder reaches a file there, but not the one indexed, so the
/// old row is never returned; and the check runs while the limit fills, so
/// the next result takes its place.
#[test]
fn a_stale_row_is_checked_against_the_indexed_file_while_the_limit_fills() {
    let mut home = Home::default();
    home.write("/home/user/notes/trip.txt", "lisbon lisbon lisbon trip");
    home.write("/home/user/notes/later.txt", "lisbon later");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let files = search.files_mut();
    files.rename_folder("/home/user/notes", "/home/user/archive");
    files.write("/home/user/notes/trip.txt", "something else entirely");
    files.write("/home/user/notes/later.txt", "lisbon later");
    let mut notes = Seen::new("/home/user/notes", search.files_mut());
    // `later.txt` keeps no object either: it was written again as a new file.
    let reply = search.query(&ask_limit("lisbon", 1), 0, &mut notes);
    assert!(shown(&reply).is_empty(), "{reply}");
    assert_eq!(notes.checks, 2, "both were checked, in rank order");
    // A file there that is the one indexed is returned, in the stale one's place.
    let mut home = Home::default();
    home.write("/home/user/notes/trip.txt", "lisbon lisbon lisbon trip");
    home.write("/home/user/notes/later.txt", "lisbon later");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    search
        .files_mut()
        .delete_unseen("/home/user/notes/trip.txt");
    let mut notes = Seen::new("/home/user/notes", search.files_mut());
    let reply = search.query(&ask_limit("lisbon", 1), 0, &mut notes);
    assert_eq!(shown(&reply), ["later.txt"]);
}

/// A file moved out of the caller's folder after it was indexed: the stale
/// index ranks it at its old path, and the check drops it.
#[test]
fn a_file_moved_out_after_indexing_is_dropped_by_the_check() {
    let mut home = Home::default();
    home.write("/home/user/notes/trip.txt", "a short trip to lisbon");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    search
        .files_mut()
        .rename("/home/user/notes/trip.txt", "/home/user/private/trip.txt");
    let mut notes = Seen::new("/home/user/notes", search.files_mut());
    let reply = search.query(&ask("lisbon"), 0, &mut notes);
    assert!(shown(&reply).is_empty(), "{reply}");
    assert!(!reply.contains("trip.txt"), "{reply}");
}

/// The manager's r260 note: past `CHECKS` checks a result, the rest are not
/// walked, and the reply says some results were not checked.
#[test]
fn a_long_stale_tail_is_not_walked_and_the_reply_says_so() {
    let mut home = Home::default();
    for n in 0..30 {
        home.write(&format!("/home/user/notes/{n}.txt"), "lisbon");
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let mut nothing = Seen::new("/home/user/notes", &Home::default());
    let reply = search.query(&ask_limit("lisbon", 2), 0, &mut nothing);
    assert_eq!(nothing.checks, CHECKS * 2);
    assert_eq!(
        Reply::parse(&reply),
        Some(Reply::Unchecked {
            hits: vec![],
            keyword: true
        }),
        "{reply}"
    );
    assert_eq!(reply, "ok 0 keyword-only unchecked");
}

/// r260 item 9: twenty hits with deep paths would pass one message; hits go
/// from the end until the reply fits, and it says some were not shown.
#[test]
fn a_reply_always_fits_one_message() {
    let mut home = Home::default();
    let deep = ["a"; 450].join("/");
    for n in 0..20 {
        home.write(&format!("/home/user/{deep}/{n}.txt"), "lisbon");
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let reply = search.query(&ask_limit("lisbon", 20), 0, &mut everything());
    assert!(reply.len() <= MAX_REPLY, "{}", reply.len());
    assert!(
        matches!(Reply::parse(&reply), Some(Reply::Unchecked { .. })),
        "{}",
        reply.lines().next().unwrap_or("")
    );
    let shown = paths(&reply).len();
    assert!((1..20).contains(&shown), "{shown}");
}
