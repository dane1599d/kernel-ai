use super::*;
use alloc::vec;

fn stat() -> Stat {
    Stat {
        kind: Kind::File,
        object: u64::MAX >> 9,
        size: u64::MAX,
        mtime: u64::MAX,
        crtime: 1,
        changed: u64::MAX,
    }
}

fn long_name(c: char) -> String {
    core::iter::repeat_n(c, 255).collect()
}

#[test]
fn every_request_round_trips() {
    let requests = [
        Request::Open {
            path: "a/../b/c.txt".into(),
            rights: u32::MAX,
            how: How::CreateFile,
        },
        Request::Stat,
        Request::List {
            after: Some(Cursor {
                hash: 7,
                name: "x".into(),
            }),
            max: MAX_LIST,
        },
        Request::Read { off: 3, len: 9 },
        Request::Write {
            off: u64::MAX,
            data: vec![0xa5; MAX_DATA],
        },
        Request::Truncate { size: 0 },
        Request::Rename {
            from: "a".into(),
            to: "b".into(),
        },
        Request::Trash { name: "t".into() },
        Request::Begin { action: 42 },
        Request::Commit,
        Request::Generation,
        Request::TrashList { after: None },
        Request::TrashList {
            after: Some(u64::MAX),
        },
        Request::TrashRestore {
            path: "notes/plan.txt".into(),
        },
        Request::EmptyTrash,
        Request::Abort,
        Request::Restore { txn: 5, action: 6 },
        Request::History,
        Request::Changes { since: 1 },
        Request::Sync,
        Request::Df,
        Request::ReadShm {
            off: u64::MAX,
            len: MAX_SHM_DATA as u32,
        },
        Request::WriteShm { off: 0, len: 1 },
        Request::Purge { object: u64::MAX },
        Request::MemoryRoot,
        Request::TrashDrop { id: u64::MAX },
    ];
    for request in requests {
        let bytes = encode_request(&request);
        assert!(bytes.len() <= MAX_MESSAGE, "{request:?}");
        assert_eq!(decode_request(&bytes), Ok(request));
    }
}

#[test]
fn every_reply_round_trips_and_the_largest_fit_one_message() {
    let full_list = Reply::Listed {
        names: (0..MAX_LIST)
            .map(|i| Listing {
                name: long_name(char::from(b'a' + (i % 26) as u8)),
                kind: Kind::Dir,
                object: u64::MAX >> 9,
            })
            .collect(),
        more: Some(Cursor {
            hash: u64::MAX,
            name: long_name('z'),
        }),
    };
    let replies = [
        Reply::Done,
        Reply::Opened(stat(), u64::MAX),
        Reply::Stat(stat()),
        full_list,
        Reply::Data(vec![1; MAX_DATA]),
        Reply::Committed { generation: 9 },
        Reply::Generation { generation: 10 },
        full_trash(),
        Reply::Emptied { count: u64::MAX },
        Reply::Restored {
            rows: vec![
                (1, Outcome::Back),
                (2, Outcome::Moved { name: "m".into() }),
                (
                    3,
                    Outcome::Beside {
                        object: 4,
                        name: "n (restored)".into(),
                    },
                ),
                (5, Outcome::Removed),
                (6, Outcome::Left { folder: true }),
            ],
            generation: 3,
        },
        Reply::History(vec![
            Version {
                snapshot: 1,
                generation: 2,
                stat: stat(),
            };
            MAX_ROWS as usize
        ]),
        Reply::Changes {
            rows: vec![stat(); MAX_ROWS as usize],
            more: true,
        },
        Reply::Space { free: 1, total: 2 },
        Reply::Failed(Error::Busy),
        Reply::Copied { len: u64::MAX },
    ];
    for reply in replies {
        let bytes = encode_reply(&reply);
        assert!(bytes.len() <= MAX_MESSAGE, "{} bytes", bytes.len());
        assert_eq!(decode_reply(&bytes), Ok(reply));
    }
}

#[test]
fn another_version_trailing_bytes_and_oversize_are_bad_requests() {
    let good = encode_request(&Request::Stat);
    let mut other = good.clone();
    other[1] = 2; // [2, ...]: kai-fs 2
    assert_eq!(decode_request(&other), Err(Error::BadRequest));
    let mut trailing = good.clone();
    trailing.push(0);
    assert_eq!(decode_request(&trailing), Err(Error::BadRequest));
    assert_eq!(decode_request(&[]), Err(Error::BadRequest));
    let big = Request::Write {
        off: 0,
        data: vec![0; MAX_MESSAGE],
    };
    assert_eq!(
        decode_request(&encode_request(&big)),
        Err(Error::BadRequest)
    );
}

/// The largest [`Reply::Trash`] fsserve sends: its path text at the budget,
/// spread over the most items.
fn full_trash() -> Reply {
    let each = MAX_TRASH_TEXT / MAX_TRASH_ITEMS;
    Reply::Trash {
        items: (0..MAX_TRASH_ITEMS)
            .map(|_| TrashItem {
                id: u64::MAX,
                path: "p".repeat(each),
                kind: Kind::Dir,
                deleted: u64::MAX,
                action: u64::MAX,
            })
            .collect(),
        more: true,
        now: u64::MAX,
    }
}

#[test]
fn one_path_at_the_whole_trash_budget_fits_one_message() {
    let reply = Reply::Trash {
        items: vec![TrashItem {
            id: u64::MAX,
            path: "p".repeat(MAX_TRASH_TEXT),
            kind: Kind::File,
            deleted: u64::MAX,
            action: u64::MAX,
        }],
        more: true,
        now: u64::MAX,
    };
    assert!(encode_reply(&reply).len() <= MAX_MESSAGE);
}

/// The bulk requests are new variants of `kai-fs 1`: their numbers are fixed,
/// so an `fs` built before them refuses them as a bad request, and the client
/// can tell that from a refusal of the read itself.
#[test]
fn the_bulk_requests_keep_their_numbers() {
    let read = encode_request(&Request::ReadShm { off: 1, len: 2 });
    assert_eq!(read, [0x82, 0x01, 0x82, 0x18, 28, 0x82, 0x01, 0x02]);
    let write = encode_request(&Request::WriteShm { off: 1, len: 2 });
    assert_eq!(write, [0x82, 0x01, 0x82, 0x18, 29, 0x82, 0x01, 0x02]);
    let copied = encode_reply(&Reply::Copied { len: 3 });
    assert_eq!(copied, [0x82, 0x01, 0x82, 0x10, 0x81, 0x03]);
}

/// `Purge`, `MemoryRoot` and `TrashDrop` are new numbers, 33 to 35, in
/// `kai-fs 1`: no
/// request an older client sends changes its bytes, and an `fs` that knows no
/// number refuses it as a bad request rather than reading it as something
/// else.
#[test]
fn the_memory_requests_take_new_numbers() {
    let purge = encode_request(&Request::Purge { object: 7 });
    assert_eq!(purge, [0x82, 0x01, 0x82, 0x18, 33, 0x81, 0x07]);
    let root = encode_request(&Request::MemoryRoot);
    assert_eq!(root, [0x82, 0x01, 0x82, 0x18, 34, 0x80]);
    let drop = encode_request(&Request::TrashDrop { id: 7 });
    assert_eq!(drop, [0x82, 0x01, 0x82, 0x18, 35, 0x81, 0x07]);
    let since = encode_request(&Request::ChangesSince {
        since: 1,
        after: None,
    });
    assert_eq!(since, [0x82, 0x01, 0x82, 0x18, 32, 0x81, 0x01]);
    assert_eq!(
        encode_request(&Request::Stat),
        [0x82, 0x01, 0x82, 0x01, 0x80]
    );
    let unknown = [0x82, 0x01, 0x82, 0x18, 37, 0x81, 0x07];
    assert_eq!(decode_request(&unknown), Err(Error::BadRequest));
}

/// S3c's `Within` is number 36, a request with nothing in it (the `Dir` it
/// asks about is moved, not named), and its answer `Within { path }` is
/// reply 18: an older `fs` refuses the request as a bad one.
#[test]
fn within_takes_new_numbers_and_reads_back() {
    let within = encode_request(&Request::Within);
    assert_eq!(within, [0x82, 0x01, 0x82, 0x18, 36, 0x80]);
    assert_eq!(decode_request(&within), Ok(Request::Within));
    for path in ["", "notes", "notes/2026 q3"] {
        let reply = Reply::Within { path: path.into() };
        assert_eq!(decode_reply(&encode_reply(&reply)), Ok(reply));
    }
}

#[test]
fn only_a_dropped_action_ends_one_and_a_refusal_or_failure_does_not() {
    use crate::{DropCause, Error};
    for e in [
        Error::Dropped(DropCause::NoSpace),
        Error::Dropped(DropCause::Io),
    ] {
        assert!(e.ends_action(), "{e:?}");
    }
    // fs answers an in-action Io as Dropped(Io); a bare Io is a read's or a
    // change's outside any action, which leaves an open one where it was.
    for e in [
        Error::Io,
        Error::NoSpace,
        Error::Permission,
        Error::Exists,
        Error::Busy,
    ] {
        assert!(!e.ends_action(), "{e:?}");
    }
}

/// H3-7, H3-10: [`restored`] keeps a Restored reply within one message
/// whatever the names: one row that is not Left, then the Left rows.
#[test]
fn a_restored_reply_fits_one_message_whatever_the_names() {
    let beside = |i: u64| {
        (
            i,
            Outcome::Beside {
                object: u64::MAX,
                name: long_name('n'),
            },
        )
    };
    let mut rows: Vec<(u64, Outcome)> = (0..u64::from(MAX_ROWS)).map(beside).collect();
    rows.push((u64::MAX, Outcome::Left { folder: true }));
    let bytes = encode_reply(&restored(rows, u64::MAX));
    assert!(bytes.len() <= MAX_MESSAGE, "{} bytes", bytes.len());
    let Ok(Reply::Restored { rows, generation }) = decode_reply(&bytes) else {
        panic!("not a Restored reply");
    };
    assert_eq!(generation, u64::MAX);
    assert_eq!(rows[0], beside(0));
    assert_eq!(rows[1], (u64::MAX, Outcome::Left { folder: true }));
    assert!(
        rows.len() > 20 && rows.len() < MAX_ROWS as usize,
        "{}",
        rows.len()
    );
    // Short rows stop only at MAX_ROWS.
    let short = (0..100).map(|i| (i, Outcome::Removed)).collect();
    let Reply::Restored { rows, .. } = restored(short, 1) else {
        panic!("not a Restored reply");
    };
    assert_eq!(rows.len(), MAX_ROWS as usize);
}

/// [`Reply::Trash`] as a client built before `now` has it.
#[derive(Debug, PartialEq, Decode)]
enum OldReply {
    #[n(12)]
    Trash {
        #[n(0)]
        items: Vec<TrashItem>,
        #[n(1)]
        more: bool,
    },
}

/// `now` is a third element after the two an older client knows, which it
/// skips: it reads the new reply as it read the old.
#[test]
fn an_older_client_reads_a_trash_list_with_now() {
    let item = TrashItem {
        id: 3,
        path: "a.txt".into(),
        kind: Kind::File,
        deleted: 5,
        action: 0,
    };
    let reply = Reply::Trash {
        items: vec![item.clone()],
        more: true,
        now: 9,
    };
    let bytes = encode_reply(&reply);
    let old = OldReply::Trash {
        items: vec![item],
        more: true,
    };
    assert_eq!(decode::<OldReply>(&bytes), Ok(old));
    assert_eq!(decode_reply(&bytes), Ok(reply));
}

/// A Busy answer is asked again `WAIT_MS` apart until it is not, and the wait
/// is counted; any other answer, or an error, comes back at once.
#[test]
fn busy_is_asked_again_until_it_clears() {
    use crate::busy::{WAIT_MS, is_busy, retried};
    let mut answers = vec![
        Reply::Failed(Error::Busy),
        Reply::Failed(Error::Busy),
        Reply::Done,
    ]
    .into_iter();
    let mut slept = Vec::new();
    let (answer, waited) = retried(
        || Ok::<_, ()>(answers.next().unwrap()),
        is_busy,
        |ms| slept.push(ms),
    );
    assert_eq!(answer, Ok(Reply::Done));
    assert_eq!(slept, [WAIT_MS, WAIT_MS]);
    assert_eq!(waited, 2 * WAIT_MS);

    for first in [Ok(Reply::Failed(Error::NotFound)), Err("no answer")] {
        let mut asked = 0;
        let (answer, waited) = retried(
            || {
                asked += 1;
                first.clone()
            },
            is_busy,
            |_| panic!("only Busy waits"),
        );
        assert_eq!((answer, waited, asked), (first.clone(), 0, 1));
    }
}

/// A holder that never lets go: asked `TRIES` more times, then its Busy is
/// the answer, after the 2 s backstop and no longer.
#[test]
fn busy_gives_up_after_the_backstop() {
    use crate::busy::{TRIES, WAIT_MS, is_busy, retried};
    let mut asked = 0;
    let (answer, waited) = retried(
        || {
            asked += 1;
            Ok::<_, ()>(Reply::Failed(Error::Busy))
        },
        is_busy,
        |_| {},
    );
    assert_eq!(answer, Ok(Reply::Failed(Error::Busy)));
    assert_eq!(asked, TRIES + 1);
    assert_eq!(waited, u64::from(TRIES) * WAIT_MS);
    assert_eq!(waited, 2_000);
}
