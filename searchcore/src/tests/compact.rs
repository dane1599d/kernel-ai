//! The index file's growth (compaction), and a listing cut at its limit.

use super::*;
use crate::Walked;

/// Saves `path` again `times` times, a walk after each.
fn resave(search: &mut Service, path: &str, times: u64) {
    for round in 0..times {
        let text = format!("note {round}: the hotel in lisbon is booked for week {round}");
        search.files_mut().write(path, &text);
        search.walk(round).unwrap();
    }
}

#[test]
fn saving_a_file_again_and_again_does_not_grow_the_file_without_end() {
    let mut home = Home::default();
    home.write("/home/user/a.txt", "the first note");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.compact_at = 2_000;
    resave(&mut search, "/home/user/a.txt", 200);
    let len = search.store().bytes.len();
    assert!(len < 6_000, "{len} bytes after 200 saves of one file");
    // What was written anew holds the index: a start reads the same files and mark.
    let disk = search.store().clone();
    let home = core::mem::take(search.files_mut());
    let (again, opened) = open(home, disk, Model::keyword());
    assert_eq!(opened, crate::Opened::Read { torn: false });
    assert_eq!(again.index().files().count(), 1);
    assert_eq!(again.index().generation, search.index().generation);
    assert_eq!(again.index().chunks(), search.index().chunks());
}

#[test]
fn an_index_that_is_itself_large_is_not_written_anew_at_every_batch() {
    let mut home = Home::default();
    for n in 0..40 {
        home.write(
            &format!("/home/user/f{n}.txt"),
            &"words about lisbon ".repeat(30),
        );
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    // The whole index is over the threshold from the first walk on.
    search.compact_at = 500;
    search.walk(0).unwrap();
    let replaced = search.store().replaces;
    for round in 1..10 {
        search
            .files_mut()
            .write("/home/user/f0.txt", &format!("change {round}"));
        search.walk(round).unwrap();
    }
    assert!(
        search.store().replaces <= replaced + 2,
        "{} rewrites in 9 walks",
        search.store().replaces - replaced
    );
}

/// A listing cut at its limit gave a folder past it no path, so a change under
/// it was not seen through the folder: the walk reconciles the whole home
/// folder, and the file trashed there leaves the index.
#[test]
fn a_trash_under_a_folder_past_the_listing_limit_still_leaves_the_index() {
    let mut home = Home::default();
    home.write("/home/user/deep/old.txt", "the old lighthouse log");
    home.write("/home/user/keep.txt", "a note about bread");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    assert_eq!(search.index().files().count(), 2);
    search
        .files_mut()
        .unlisted
        .push(String::from("/home/user/deep"));
    search.files_mut().delete("/home/user/deep/old.txt");
    let walked = search.walk(1).unwrap();
    assert!(
        matches!(walked, Walked::Indexed { removed: 1, .. }),
        "{walked:?}"
    );
    assert_eq!(search.index().files().count(), 1);
    assert!(paths(&search.query(&ask("lighthouse"), 1, &mut everything())).is_empty());
}
