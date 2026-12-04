//! S3c: a query is ranked over the folder the caller's `Dir` is rooted at, and
//! each hit is checked again through that `Dir` before it is sent.

use super::*;
use crate::access::{Rooted, recheck};
use crate::text::{Hit, Reply};
use alloc::vec;

fn hit(path: &str) -> Hit {
    Hit {
        score: 500,
        modified_ns: 7,
        offset: 0,
        len: 4,
        path: path.to_string(),
    }
}

#[test]
fn a_root_is_clean_and_in_the_home_folder() {
    assert!(Rooted::new("/home/user").is_some());
    assert!(Rooted::new("/home/user/notes").is_some());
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
}

#[test]
fn a_rooted_dir_reads_under_its_root_by_whole_components() {
    let mut notes = Rooted::new("/home/user/notes").unwrap();
    assert!(notes.may_read("/home/user/notes/trip.txt"));
    assert!(notes.may_read("/home/user/notes/2026/q3.txt"));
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
    let mut home = Rooted::new("/home/user").unwrap();
    assert!(home.may_read("/home/user/a.txt"));
    assert_eq!(home.relative("/home/user/a/b.txt"), Some("a/b.txt"));
    assert!(!home.may_read("/home/username/a.txt"));
}

#[test]
fn a_query_through_a_rooted_dir_ranks_only_what_is_under_it() {
    let mut home = Home::default();
    home.write("/home/user/private/plan.txt", "lisbon lisbon lisbon hotel");
    home.write("/home/user/notes/trip.txt", "a short trip to lisbon");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let mut notes = Rooted::new("/home/user/notes").unwrap();
    let seen = search.query(&ask("lisbon hotel"), 0, &mut notes);
    assert_eq!(paths(&seen), ["/home/user/notes/trip.txt"]);
    let mut all = Rooted::new("/home/user").unwrap();
    let both = search.query(&ask("lisbon hotel"), 0, &mut all);
    assert_eq!(paths(&both).len(), 2);
}

#[test]
fn a_hit_the_dir_does_not_reach_is_taken_out_and_the_count_follows() {
    let reply = Reply::Hits(vec![hit("/home/user/a.txt"), hit("/home/user/b.txt")]).encode();
    let checked = recheck(&reply, |path| path.ends_with("b.txt"));
    assert_eq!(checked, Reply::Hits(vec![hit("/home/user/b.txt")]).encode());
    assert!(checked.starts_with("ok 1"), "{checked}");
    let keyword = Reply::Keyword(vec![hit("/home/user/a.txt")]).encode();
    assert_eq!(recheck(&keyword, |_| false), "ok 0 keyword-only");
    let err = Reply::Err("no lease".to_string()).encode();
    assert_eq!(recheck(&err, |_| panic!("an err has no hits")), err);
    for junk in ["", "ok 2\nhit 1 2 3 4 /home/user/a.txt", "hello"] {
        assert!(recheck(junk, |_| true).starts_with("err "), "{junk:?}");
    }
}

/// The manager's S3c note: a root admits whole path components only, so
/// `/home/user/a` never admits `/home/user/ab`.
#[test]
fn a_root_never_admits_a_sibling_that_starts_with_its_name() {
    let mut a = Rooted::new("/home/user/a").unwrap();
    assert!(a.may_read("/home/user/a/x.txt"));
    assert!(!a.may_read("/home/user/ab/x.txt"));
    assert!(!a.may_read("/home/user/ab"));
    assert!(!a.may_read("/home/user/a.txt"));
    assert_eq!(a.relative("/home/user/ab/x.txt"), None);
}

/// A file moved out of the caller's folder after it was indexed: the index,
/// not walked since, still ranks it at its old path, and the check through the
/// caller's `Dir` after ranking takes it out (with its offset and length, all
/// the hit carries of its text).
#[test]
fn a_file_moved_out_after_indexing_is_dropped_by_the_check_after_ranking() {
    use crate::Files;
    let mut home = Home::default();
    home.write("/home/user/notes/trip.txt", "a short trip to lisbon");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    search
        .files_mut()
        .rename("/home/user/notes/trip.txt", "/home/user/private/trip.txt");
    let mut notes = Rooted::new("/home/user/notes").unwrap();
    let ranked = search.query(&ask("lisbon"), 0, &mut notes.clone());
    assert_eq!(
        paths(&ranked),
        ["/home/user/notes/trip.txt"],
        "the index is stale"
    );
    // What the caller's Dir reaches now: the file is no longer under notes/.
    let checked = recheck(&ranked, |path| {
        notes.may_read(path) && search.files_mut().present(path).unwrap()
    });
    assert!(paths(&checked).is_empty(), "{checked}");
    assert!(!checked.contains("trip.txt"), "{checked}");
}
