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

/// The cut listing's reconcile lists and opens all of home: once a minute at
/// most, not at every walk that has a change.
#[test]
fn a_cut_listing_reconciles_home_at_most_once_a_minute() {
    let mut home = Home::default();
    home.write("/home/user/deep/old.txt", "the old lighthouse log");
    home.write("/home/user/deep/older.txt", "the older lighthouse log");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    search
        .files_mut()
        .unlisted
        .push(String::from("/home/user/deep"));
    search.files_mut().delete("/home/user/deep/old.txt");
    search.walk(1).unwrap();
    assert_eq!(search.index().files().count(), 1);
    // Inside the minute the next one is left until it is due.
    search.files_mut().delete("/home/user/deep/older.txt");
    search.walk(2_000_000_000).unwrap();
    assert_eq!(search.index().files().count(), 1);
    search.files_mut().write("/home/user/x.txt", "bread");
    search.walk(crate::CUT_RECONCILE_NS + 2).unwrap();
    assert_eq!(search.index().files().count(), 1, "x is new, older gone");
    assert!(paths(&search.query(&ask("lighthouse"), 1, &mut everything())).is_empty());
}

/// A file that starts between the threshold and the cap, full of the dead
/// records of earlier saves, is written anew at the first batch, not at twice its
/// own length.
#[test]
fn a_big_file_full_of_dead_records_is_written_anew_at_the_first_batch_after_a_start() {
    let mut home = Home::default();
    home.write("/home/user/a.txt", "the first note");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.compact_at = usize::MAX;
    resave(&mut search, "/home/user/a.txt", 60);
    let dead = search.store().bytes.len();
    assert_eq!(search.store().replaces, 1, "only the fresh file so far");
    let disk = search.store().clone();
    let home = core::mem::take(search.files_mut());
    let (mut again, _) = open(home, disk, Model::keyword());
    again.compact_at = dead / 2;
    again.read_cap = dead * 2;
    again.files_mut().write("/home/user/a.txt", "one more");
    again.walk(0).unwrap();
    assert_eq!(again.store().replaces, 2, "one rewrite at the first batch");
    assert!(again.store().bytes.len() < dead / 4);
}

/// Growth across restarts: a live index over half the cap, saved again and
/// again with a restart now and then, never makes a file the next start would
/// refuse to read.
#[test]
fn re_saves_across_restarts_never_pass_the_read_cap() {
    let mut home = Home::default();
    for n in 0..30 {
        home.write(
            &format!("/home/user/f{n}.txt"),
            &"words about lisbon and bread ".repeat(12),
        );
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let live = search.store().bytes.len();
    let cap = live + live / 3;
    // The live index is over half the cap, so doubling would pass it.
    {
        let service = &mut search;
        service.compact_at = cap / 2;
        service.read_cap = cap;
        service.cap_slack = cap / 8;
    }
    for round in 1..150u64 {
        let text = format!("changed {round} ").repeat(8);
        search.files_mut().write("/home/user/f0.txt", &text);
        search.walk(round).unwrap();
        assert!(
            search.store().bytes.len() <= cap,
            "{} bytes past the cap {cap} at round {round}",
            search.store().bytes.len()
        );
        if round % 70 == 0 {
            let disk = search.store().clone();
            let home = core::mem::take(search.files_mut());
            let (mut again, opened) = open(home, disk, Model::keyword());
            assert_eq!(opened, crate::Opened::Read { torn: false }, "round {round}");
            again.compact_at = cap / 2;
            again.read_cap = cap;
            again.cap_slack = cap / 8;
            search = again;
        }
    }
}

/// An index written anew goes out in batches of a few hundred KiB, a file's
/// records spread over them, and reads back the same.
#[test]
fn an_index_written_anew_in_several_batches_reads_back_whole() {
    let mut home = Home::default();
    for n in 0..8 {
        let words: Vec<String> = (0..12_000).map(|k| format!("w{n}x{k}")).collect();
        home.write(&format!("/home/user/f{n}.txt"), &words.join(" "));
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let before = search.index().chunks();
    let replaced = search.store().replaces;
    search.rewrite(search.index().generation).unwrap();
    let disk = search.store().clone();
    assert_eq!(disk.replaces, replaced + 1);
    assert!(
        disk.bytes.len() > 3 * crate::REWRITE_BATCH,
        "{} bytes: not several batches",
        disk.bytes.len()
    );
    let home = core::mem::take(search.files_mut());
    let (again, opened) = open(home, disk, Model::keyword());
    assert_eq!(opened, crate::Opened::Read { torn: false });
    assert_eq!(again.index().files().count(), 8);
    assert_eq!(again.index().chunks(), before);
    assert_eq!(again.index().generation, search.index().generation);
}
