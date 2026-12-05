//! The walk, the index file across a crash, the model's lease, and the caller's
//! `Dir`.

use super::*;
use crate::{BATCH_FILES, BATCH_TEXT, IDLE_NS, Opened, Walked};
use alloc::format;
use alloc::vec;
use semindex::Refused;

const MINUTE: u64 = 60 * 1_000_000_000;

pub(super) fn trip() -> Home {
    let mut home = Home::default();
    home.write("/home/user/notes/trip.txt", "the hotel in lisbon is booked");
    home.write("/home/user/notes/soup.txt", "a soup recipe with bread");
    home
}

#[test]
fn a_file_changes_reports_is_found_after_one_walk() {
    let (mut search, opened) = open(trip(), Disk::default(), Model::keyword());
    assert_eq!(opened, Opened::New);
    let walked = search.walk(0).unwrap();
    assert_eq!(
        walked,
        Walked::Indexed {
            files: 2,
            removed: 0,
            skipped: 0,
            failed: 0,
            gave_up: vec![],
            unindexed: 0,
            say_full: false,
            generation: 2
        }
    );
    let reply = search.query(&ask("lisbon hotel"), 0, &mut everything());
    assert_eq!(paths(&reply), ["/home/user/notes/trip.txt"]);
    // A walk with nothing new writes nothing.
    let appends = search.store().appends;
    search.walk(0).unwrap();
    assert_eq!(search.store().appends, appends);
}

#[test]
fn the_index_is_read_back_from_its_file_as_it_was() {
    let (mut search, _) = open(trip(), Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let disk = search.store().clone();
    let index = search.index().clone();
    let (again, opened) = open(trip(), disk, Model::keyword());
    assert_eq!(opened, Opened::Read { torn: false });
    assert_eq!(again.index(), &index);
}

/// A crash in the middle of the walk's one batch: the torn tail is cut off when the
/// file is read back, and the next walk indexes the file again.
/// The power goes while a walk appends its batch, and the agent starts again from
/// what is on the disk.
fn crash(search: &mut Service, nth_append: usize) -> Service {
    let at = search.store().appends + nth_append;
    search.store_mut().tear = Some((at, 40));
    assert!(search.walk(0).is_err(), "the power went");
    let disk = Disk {
        tear: None,
        ..search.store().clone()
    };
    let home = core::mem::take(search.files_mut());
    let (search, opened) = open(home, disk, Model::keyword());
    assert_eq!(opened, Opened::Read { torn: true });
    search
}

/// A crash in the middle of the walk's one batch: the torn tail is cut off when the
/// file is read back, and the next walk indexes the file again.
#[test]
fn a_batch_torn_before_its_commit_is_indexed_again() {
    let (mut search, _) = open(trip(), Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    search
        .files_mut()
        .write("/home/user/notes/flight.txt", "the flight to lisbon");
    let mut search = crash(&mut search, 1);
    assert_eq!(
        search.index().generation,
        2,
        "the mark is where the walk began"
    );
    assert!(
        search
            .index()
            .files()
            .all(|f| !f.path.ends_with("flight.txt"))
    );
    assert_eq!(
        search.query(&ask("flight"), 0, &mut everything()),
        "ok 0 keyword-only"
    );
    search.walk(0).unwrap();
    assert_eq!(search.index().generation, 3);
    let reply = search.query(&ask("flight"), 0, &mut everything());
    assert_eq!(paths(&reply), ["/home/user/notes/flight.txt"]);
}

/// A batch is bounded by the text it is built from, not only by its files and
/// frames: a few large files make several, each holding its records in memory.
#[test]
fn a_batch_closes_at_its_share_of_text() {
    let mut home = Home::default();
    let mib = 1usize << 20;
    let files = 10;
    let text = "word ".repeat(mib / 5);
    for n in 0..files {
        home.write(&format!("/home/user/big/{n}.txt"), &text);
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let per_batch = (BATCH_TEXT as usize / text.len()).max(1);
    assert!(per_batch < files && per_batch < BATCH_FILES);
    assert_eq!(search.store().appends, files.div_ceil(per_batch));
    assert_eq!(search.index().files().count(), files);
    // One file over the share is a batch of its own, not refused.
    let mut home = Home::default();
    home.write(
        "/home/user/huge.txt",
        &"word ".repeat(BATCH_TEXT as usize / 5),
    );
    home.write("/home/user/a.txt", "small");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    assert_eq!(search.index().files().count(), 2);
}

/// The text a batch counts is what was read: files that grew after they were
/// listed (an app can) close the batch as soon as it is past its share.
#[test]
fn a_file_that_grew_after_it_was_listed_counts_as_read() {
    let mut home = Home::default();
    let text = "word ".repeat((1 << 20) / 5);
    let files = 10;
    for n in 0..files {
        let path = format!("/home/user/grew/{n}.txt");
        home.write(&path, &text);
        home.listed_small.push(path);
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    // A batch goes once it is past its share: the file that took it there is its last.
    let per_batch = BATCH_TEXT as usize / text.len() + 1;
    assert!(per_batch < files && per_batch < BATCH_FILES);
    assert_eq!(search.store().appends, files.div_ceil(per_batch));
    assert_eq!(search.index().files().count(), files);
}

/// What `status` and a walk say once an index has no more room.
fn unindexed(walked: Walked) -> (usize, bool) {
    match walked {
        Walked::Indexed {
            unindexed,
            say_full,
            ..
        } => (unindexed, say_full),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_index_with_no_room_leaves_new_files_out_and_says_so_once() {
    let mut home = Home::default();
    let words = |n: usize| -> String {
        (0..400)
            .map(|k| format!("w{n}x{k}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    for n in 0..40 {
        home.write(&format!("/home/user/f{n:02}.txt"), &words(n));
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.read_cap = 60_000;
    search.cap_slack = 10_000;
    let (left_out, say) = unindexed(search.walk(0).unwrap());
    let held = search.index().files().count();
    assert!(
        left_out > 0 && held > 5 && held + left_out == 40,
        "{held} {left_out}"
    );
    assert!(say, "the first walk to find it full says so");
    assert!(search.full());
    assert!(
        search
            .status()
            .ends_with("the index is full and some files are not searchable"),
        "{}",
        search.status()
    );
    assert!(
        search.store().bytes.len() <= 60_000 - 10_000,
        "{}",
        search.store().bytes.len()
    );
    // The next pass finds the same, says nothing, and reads none of them again:
    // the room is as it was.
    let reads = search.files_mut().reads;
    let (again, say) = unindexed(search.walk(1).unwrap());
    assert_eq!(search.files_mut().reads, reads, "left-out files read again");
    assert_eq!((again, say), (left_out, false));
    assert_eq!(search.index().files().count(), held);
    assert!(search.store().bytes.len() <= 50_000);
    // A change to a file the index holds, a move and a removal still land.
    let kept = search.index().files().next().unwrap().path.clone();
    let moved = search.index().files().nth(1).unwrap().path.clone();
    let gone = search.index().files().nth(2).unwrap().path.clone();
    search
        .files_mut()
        .write(&kept, "changed to something short");
    search.files_mut().rename(&moved, "/home/user/moved.txt");
    search.files_mut().delete(&gone);
    let (still, say) = unindexed(search.walk(2).unwrap());
    assert!(!say);
    let paths: Vec<_> = search.index().files().map(|f| f.path.clone()).collect();
    assert!(
        paths.contains(&String::from("/home/user/moved.txt")),
        "{paths:?}"
    );
    assert!(!paths.contains(&moved) && !paths.contains(&gone));
    let entry = search.index().files().find(|f| f.path == kept).unwrap();
    assert_eq!(entry.chunks.len(), 1);
    // The room those freed (their dead records are written out of the file at
    // the next walk that finds no room) lets files in again, up to the cap.
    let mut room = still;
    let reads = search.files_mut().reads;
    for round in 3..6 {
        room = unindexed(search.walk(round).unwrap()).0;
        assert!(search.store().bytes.len() <= 60_000);
    }
    assert!(room < left_out, "{room} left out, was {left_out}");
    assert!(
        search.files_mut().reads > reads,
        "read again once room was made"
    );
    // Everything gone from the home folder leaves no one out, and the flag clears.
    for n in 0..40 {
        search
            .files_mut()
            .delete(&format!("/home/user/f{n:02}.txt"));
    }
    search.files_mut().delete("/home/user/moved.txt");
    for round in 3..10 {
        let (_, _) = unindexed(search.walk(round).unwrap());
    }
    assert!(search.store().bytes.len() <= 60_000);
    assert!(!search.full());
    assert!(!search.status().contains("full"), "{}", search.status());
}

/// A walk of several batches leaves a gap after each but the last, so a writer
/// that waits on `fs` for the volume gets in between them.
#[test]
fn a_walk_pauses_between_its_batches_and_not_after_the_last() {
    let mut home = Home::default();
    for n in 0..BATCH_FILES * 2 + 4 {
        home.write(&format!("/home/user/inbox/{n:02}.txt"), "invoice number");
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let disk = search.store();
    assert_eq!(disk.appends, 3, "three batches");
    assert_eq!(disk.gaps, 2, "a gap between each and the next");
    // A walk of one batch pauses not at all.
    let (mut one, _) = open(Home::default(), Disk::default(), Model::keyword());
    one.files_mut().write("/home/user/a.txt", "invoice number");
    one.walk(0).unwrap();
    assert_eq!((one.store().appends, one.store().gaps), (1, 0));
}

/// A crash in a later batch of a long walk: the batches before it are kept, the
/// mark stays where the walk began, and the next walk does them all again.
#[test]
fn a_walk_cut_short_between_batches_is_done_again_from_its_start() {
    let mut home = Home::default();
    for n in 0..BATCH_FILES + 4 {
        let text = format!("invoice number {n}");
        home.write(&format!("/home/user/inbox/{n:02}.txt"), &text);
    }
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    let mut search = crash(&mut search, 2);
    assert_eq!(search.index().files().count(), BATCH_FILES);
    assert_eq!(
        search.index().generation,
        0,
        "only the last batch moves the mark"
    );
    search.walk(0).unwrap();
    assert_eq!(search.index().files().count(), BATCH_FILES + 4);
    assert_eq!(search.index().generation, (BATCH_FILES + 4) as u64);
}

#[test]
fn an_index_of_another_format_or_embedder_is_rebuilt_not_read() {
    let (mut keyword, _) = open(trip(), Disk::default(), Model::keyword());
    keyword.walk(0).unwrap();
    let words_only = keyword.store().clone();
    // The same file, opened for an index whose vectors come from a model.
    let (mut search, opened) = open(trip(), words_only, Model::topics());
    assert_eq!(opened, Opened::Rebuilt(Refused::Embedder));
    assert_eq!(search.index().files().count(), 0, "nothing of it was read");
    assert_eq!(search.index().generation, 0);
    search.walk(0).unwrap();
    assert_eq!(search.index().files().count(), 2);
    // Another format, or bytes that are no index at all.
    for bytes in [b"kai-index 0\n".to_vec(), b"\x00\x01garbage".to_vec()] {
        let disk = Disk {
            bytes,
            ..Disk::default()
        };
        let (search, opened) = open(trip(), disk, Model::keyword());
        assert_eq!(opened, Opened::Rebuilt(Refused::Magic));
        assert_eq!(
            search.store().bytes,
            semindex::fresh(&Default::default()).unwrap()
        );
    }
}

#[test]
fn indexing_waits_while_there_is_no_room_for_the_model() {
    let model = Model {
        room: false,
        ..Model::topics()
    };
    let loads = model.loads.clone();
    let (mut search, _) = open(trip(), Disk::default(), model);
    let appends = search.store().appends;
    assert_eq!(search.walk(0).unwrap(), Walked::NoRoom);
    assert_eq!(loads.get(), 0, "never mapped");
    assert_eq!(search.store().appends, appends, "nothing written");
    assert_eq!(search.index().files().count(), 0);
    // A query still answers, by keyword, with nothing mapped.
    let reply = search.query(&ask("lisbon"), 0, &mut everything());
    assert_eq!(paths(&reply), Vec::<String>::new());
    assert_eq!(loads.get(), 0);
    search.models_mut().room = true;
    assert!(matches!(
        search.walk(0).unwrap(),
        Walked::Indexed { files: 2, .. }
    ));
    assert_eq!(loads.get(), 1);
}

#[test]
fn the_model_is_unmapped_after_five_idle_minutes() {
    let model = Model::topics();
    let (loads, live) = (model.loads.clone(), model.live.clone());
    let (mut search, _) = open(trip(), Disk::default(), model);
    search.walk(0).unwrap();
    assert!(search.holds_model());
    assert_eq!(live.get(), 1);
    assert!(!search.idle(5 * MINUTE - 1), "not yet");
    // A query uses it, which starts the five minutes again.
    let reply = search.query(&ask("travel"), 4 * MINUTE, &mut everything());
    assert_eq!(
        paths(&reply),
        ["/home/user/notes/trip.txt"],
        "found by meaning"
    );
    assert!(!search.idle(4 * MINUTE + IDLE_NS - 1));
    assert!(search.idle(4 * MINUTE + IDLE_NS));
    assert!(!search.holds_model());
    assert_eq!(live.get(), 0, "unmapped");
    // The next use maps it again.
    search.query(&ask("travel"), 20 * MINUTE, &mut everything());
    assert_eq!((loads.get(), live.get()), (2, 1));
}

/// A hit whose path the caller's `Dir` refuses is never returned, and does not take
/// a place under the limit.
#[test]
fn a_hit_the_callers_dir_refuses_is_never_returned() {
    let mut home = trip();
    home.write(
        "/home/user/private/lisbon.txt",
        "lisbon lisbon lisbon hotel hotel",
    );
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let all = search.query(&ask("lisbon hotel"), 0, &mut everything());
    assert_eq!(
        paths(&all)[0],
        "/home/user/private/lisbon.txt",
        "the best match"
    );
    let mut notes = Dir(vec!["/home/user/notes"]);
    let request = crate::text::Request {
        limit: Some(1),
        ..crate::text::Request::parse(&ask("lisbon hotel")).unwrap()
    };
    let reply = search.query(&request.encode(), 0, &mut notes);
    assert_eq!(paths(&reply), ["/home/user/notes/trip.txt"]);
    assert!(!reply.contains("private"), "{reply}");
    let mut nothing = Dir(vec![]);
    assert_eq!(
        search.query(&ask("lisbon"), 0, &mut nothing),
        "ok 0 keyword-only"
    );
}

#[test]
fn a_file_deleted_renamed_or_replaced_follows_in_the_index() {
    let (mut search, _) = open(trip(), Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let home = search.files_mut();
    home.delete("/home/user/notes/soup.txt");
    home.rename("/home/user/notes/trip.txt", "/home/user/travel/trip.txt");
    // A new file where the old trip was: another object, at its old path.
    home.write("/home/user/notes/trip.txt", "the agenda for the meeting");
    let walked = search.walk(0).unwrap();
    assert!(
        matches!(
            walked,
            Walked::Indexed {
                files: 2,
                removed: 1,
                ..
            }
        ),
        "{walked:?}"
    );
    let reply = search.query(&ask("lisbon"), 0, &mut everything());
    assert_eq!(paths(&reply), ["/home/user/travel/trip.txt"]);
    let reply = search.query(&ask("agenda"), 0, &mut everything());
    assert_eq!(paths(&reply), ["/home/user/notes/trip.txt"]);
    assert_eq!(
        search.query(&ask("soup"), 0, &mut everything()),
        "ok 0 keyword-only"
    );
    // What it holds reads back from its file.
    let disk = search.store().clone();
    let index = search.index().clone();
    let (again, _) = open(Home::default(), disk, Model::keyword());
    assert_eq!(again.index(), &index);
}

#[test]
fn files_outside_the_scope_too_large_or_not_text_are_skipped() {
    let mut home = Home::default();
    home.write("/home/user/a.txt", "lisbon");
    home.write("/home/user/b.bin", "\0\u{1}binary");
    home.write(
        "/home/user/big.txt",
        &"x ".repeat((semindex::index::MAX_FILE / 2 + 1) as usize),
    );
    let mut scope = Scope::new();
    scope.exclude("/home/user/secret").unwrap();
    home.write("/home/user/secret/lisbon.txt", "lisbon");
    let (mut search, _) = Search::open(home, Disk::default(), Model::keyword(), scope).unwrap();
    let walked = search.walk(0).unwrap();
    assert!(
        matches!(
            walked,
            Walked::Indexed {
                files: 1,
                skipped: 3,
                ..
            }
        ),
        "{walked:?}"
    );
    let reply = search.query(&ask("lisbon"), 0, &mut everything());
    assert_eq!(paths(&reply), ["/home/user/a.txt"]);
}

#[test]
fn a_request_out_of_shape_is_answered_with_an_err() {
    let (mut search, _) = open(trip(), Disk::default(), Model::keyword());
    for request in ["", "search 2\nquery x", "search 1\nquery ", "query lisbon"] {
        let reply = search.query(request, 0, &mut everything());
        assert_eq!(reply, "err not a search 1 request");
    }
}

/// The review's first HIGH: only what the caller may read is ranked. Files it may
/// not read, however well they match, take no place under the cut and no part in
/// the score of what it may read.
#[test]
fn files_the_caller_may_not_read_are_not_ranked_at_all() {
    let mut home = Home::default();
    for n in 0..30 {
        home.write(
            &format!("/home/user/private/{n}.txt"),
            "lisbon lisbon lisbon hotel",
        );
    }
    home.write("/home/user/notes/trip.txt", "a short trip to lisbon");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let mut notes = Dir(vec!["/home/user/notes"]);
    let seen = search.query(&ask("lisbon hotel"), 0, &mut notes);
    assert_eq!(paths(&seen), ["/home/user/notes/trip.txt"]);
    // The same reply as from an index that never held the private files: they
    // told the caller nothing, not even through the score.
    let mut alone = Home::default();
    for _ in 0..30 {
        alone.write("/home/user/scratch.txt", "x");
    }
    alone.delete("/home/user/scratch.txt");
    alone.write("/home/user/notes/trip.txt", "a short trip to lisbon");
    let (mut only, _) = open(alone, Disk::default(), Model::keyword());
    only.walk(0).unwrap();
    let mut everyone = everything();
    let reference = only.query(&ask("lisbon hotel"), 0, &mut everyone);
    let score = |reply: &str| {
        reply
            .lines()
            .nth(1)
            .map(|l| l.split(' ').nth(1).map(String::from))
    };
    assert_eq!(score(&seen), score(&reference), "{seen}\n{reference}");
}

/// A lease refused or taken back partway holds back the files still to embed:
/// no chunk goes in without its vector. Once llm gives leases again, the next
/// walk indexes the rest, every chunk with its vector.
#[test]
fn a_walk_held_back_by_the_lease_keeps_no_chunk_without_its_vector() {
    let model = Model::topics();
    let lease = model.lease.clone();
    lease.set(1);
    let (mut search, _) = open(trip(), Disk::default(), model);
    let Walked::HeldBack { generation } = search.walk(0).unwrap() else {
        panic!("held back");
    };
    // The one file leased its vectors went in; the other waits, with the mark
    // below it.
    assert_eq!(search.index().files().count(), 1);
    assert!(generation < 2, "{generation}");
    lease.set(u32::MAX);
    assert!(matches!(
        search.walk(1).unwrap(),
        Walked::Indexed { files: 1.., .. }
    ));
    assert_eq!(search.index().files().count(), 2);
    let chunks: Vec<_> = search.index().files().flat_map(|f| &f.chunks).collect();
    assert!(chunks.len() >= 2);
    assert!(chunks.iter().all(|c| c.vector.is_some()));
}

/// A file trashed while llm refuses the lease still leaves the index at once:
/// a removal needs no vector. The file edited in the same walk keeps its old
/// entry, with the mark below its change, until a walk is leased again; and
/// while the lease is refused, status and query replies say keyword-only.
#[test]
fn a_trash_lands_under_a_refused_lease_and_the_edit_waits_for_one() {
    let model = Model::topics();
    let lease = model.lease.clone();
    let (mut search, _) = open(trip(), Disk::default(), model);
    search.walk(0).unwrap();
    assert_eq!(search.index().files().count(), 2);
    search.files_mut().delete("/home/user/notes/soup.txt");
    search.files_mut().write(
        "/home/user/notes/trip.txt",
        "the ferry to porto, a trip by the bank",
    );
    lease.set(0);
    let Walked::HeldBack { generation } = search.walk(1).unwrap() else {
        panic!("held back");
    };
    let held: Vec<&str> = search.index().files().map(|f| f.path.as_str()).collect();
    assert_eq!(held, ["/home/user/notes/trip.txt"], "the trash landed");
    assert!(generation < search.files_mut().generation, "{generation}");
    assert!(
        search.status().ends_with(" model held-back"),
        "{}",
        search.status()
    );
    let reply = search.query(&ask("lisbon hotel"), 1, &mut everything());
    assert!(reply.starts_with("ok 1 keyword-only\n"), "{reply}");
    assert_eq!(paths(&reply), ["/home/user/notes/trip.txt"]);
    assert!(paths(&search.query(&ask("ferry porto"), 1, &mut everything())).is_empty());
    lease.set(u32::MAX);
    assert!(matches!(
        search.walk(2).unwrap(),
        Walked::Indexed { files: 1, .. }
    ));
    let reply = search.query(&ask("ferry porto"), 2, &mut everything());
    assert!(reply.starts_with("ok 1\n"), "{reply}");
    assert!(search.status().ends_with(" model mapped"));
    let chunks: Vec<_> = search.index().files().flat_map(|f| &f.chunks).collect();
    assert!(chunks.iter().all(|c| c.vector.is_some()));
}

/// With no embedder on the disk, status and every reply say search is by
/// keyword alone; once the embedder comes, the keyword-only index is rebuilt,
/// never read, and status names the embedder.
#[test]
fn status_and_replies_say_keyword_only_until_the_embedder_comes() {
    let (mut keyword, _) = open(trip(), Disk::default(), Model::keyword());
    assert_eq!(
        keyword.status(),
        "ok keyword-only files 0 chunks 0 generation 0 model none"
    );
    keyword.walk(0).unwrap();
    assert!(keyword.keyword_only());
    let status = keyword.status();
    assert!(
        status.starts_with("ok keyword-only files 2 chunks "),
        "{status}"
    );
    assert!(status.ends_with(" model none"), "{status}");
    let reply = keyword.query(&ask("hotel"), 0, &mut everything());
    assert!(reply.starts_with("ok 1 keyword-only\n"), "{reply}");
    let words_only = keyword.store().clone();
    let (mut search, opened) = open(trip(), words_only, Model::topics());
    assert_eq!(opened, Opened::Rebuilt(Refused::Embedder));
    assert_eq!(
        search.status(),
        "ok embedder topics-test files 0 chunks 0 generation 0 model unmapped"
    );
    search.walk(0).unwrap();
    assert!(search.status().ends_with(" model mapped"));
    let reply = search.query(&ask("hotel"), 0, &mut everything());
    assert!(reply.starts_with("ok 1\n"), "{reply}");
}

/// A file trashed straight from the home folder changes only the home folder,
/// whose row carries its path: the file leaves the index at the next walk.
#[test]
fn a_file_trashed_straight_from_home_leaves_the_index() {
    let mut home = trip();
    home.write("/home/user/lighthouse.txt", "the lighthouse keeper's log");
    let (mut search, _) = open(home, Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    assert_eq!(search.index().files().count(), 3);
    search.files_mut().delete("/home/user/lighthouse.txt");
    assert!(matches!(
        search.walk(1).unwrap(),
        Walked::Indexed { removed: 1, .. }
    ));
    assert!(paths(&search.query(&ask("lighthouse"), 1, &mut everything())).is_empty());
    assert_eq!(search.index().files().count(), 2);
}

/// `fs`'s generation counts the agent's own appends to the index: a walk that
/// finds nothing to record moves its mark on without writing, so an idle home
/// folder costs no write at all.
#[test]
fn a_walk_with_nothing_to_record_writes_nothing() {
    let (mut search, _) = open(trip(), Disk::default(), Model::keyword());
    search.walk(0).unwrap();
    let appends = search.store().appends;
    for round in 1..5 {
        // The agent's own last append, seen by `changes(since)` with no rows.
        search.files_mut().generation += 1;
        let now = search.files_mut().generation;
        search.walk(round).unwrap();
        assert_eq!(search.index().generation, now);
    }
    assert_eq!(search.store().appends, appends, "no mark-only appends");
    // The next real change writes the mark with its records.
    search
        .files_mut()
        .write("/home/user/notes/flight.txt", "the flight to lisbon");
    search.walk(9).unwrap();
    assert_eq!(search.store().appends, appends + 1);
    let disk = search.store().clone();
    let home = core::mem::take(search.files_mut());
    let (again, _) = open(home, disk, Model::keyword());
    assert_eq!(again.index().generation, search.index().generation);
}
