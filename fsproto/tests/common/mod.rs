//! The replies the tests share; each test file uses some of it.

#![allow(dead_code)]

use fsproto::*;

pub fn stat() -> Stat {
    Stat {
        kind: Kind::File,
        object: 1,
        size: 2,
        mtime: 3,
        crtime: 4,
        changed: 5,
    }
}

pub fn every_reply() -> Vec<Reply> {
    let item = TrashItem {
        id: 1,
        path: "a/b".into(),
        kind: Kind::File,
        deleted: 2,
        action: 3,
    };
    vec![
        Reply::Done,
        Reply::Opened(stat(), 7),
        Reply::Stat(stat()),
        Reply::Listed {
            names: vec![Listing {
                name: "n".into(),
                kind: Kind::File,
                object: 1,
            }],
            more: Some(Cursor {
                hash: 1,
                name: "n".into(),
            }),
        },
        Reply::Data(vec![9; MAX_DATA]),
        Reply::Committed { generation: 1 },
        Reply::Restored {
            rows: vec![(1, Outcome::Back)],
            generation: 2,
        },
        Reply::History(vec![Version {
            snapshot: 1,
            generation: 2,
            stat: stat(),
        }]),
        Reply::Changes {
            rows: vec![stat(); 4],
            more: true,
        },
        Reply::Space { free: 1, total: 2 },
        Reply::Failed(Error::Busy),
        Reply::Generation { generation: 3 },
        Reply::Trash {
            items: vec![item; 4],
            more: false,
            now: 5,
        },
        Reply::Emptied { count: 1 },
        Reply::Snapshot {
            id: 1,
            generation: 2,
        },
        Reply::Model { len: 1, fnv: 2 },
        Reply::Copied { len: 3 },
        Reply::ChangesPage {
            rows: vec![stat(); 4],
            more: true,
            upto: 6,
            fallbacks: 7,
        },
        Reply::Within { path: "x/y".into() },
    ]
}

/// A reply's variant number, written out with no wildcard: a new `Reply`
/// variant does not compile here until it is given a number, and
/// [`every_reply`] is checked to hold one of each, so no variant ships
/// without a decode arm (`reply_decode`).
pub fn number(r: &Reply) -> u32 {
    match r {
        Reply::Done => 0,
        Reply::Opened(..) => 1,
        Reply::Stat(_) => 2,
        Reply::Listed { .. } => 3,
        Reply::Data(_) => 4,
        Reply::Committed { .. } => 5,
        Reply::Restored { .. } => 6,
        Reply::History(_) => 7,
        Reply::Changes { .. } => 8,
        Reply::Space { .. } => 9,
        Reply::Failed(_) => 10,
        Reply::Generation { .. } => 11,
        Reply::Trash { .. } => 12,
        Reply::Emptied { .. } => 13,
        Reply::Snapshot { .. } => 14,
        Reply::Model { .. } => 15,
        Reply::Copied { .. } => 16,
        Reply::ChangesPage { .. } => 17,
        Reply::Within { .. } => 18,
    }
}
