//! `Reply`'s decoder in a debug build reserved 0x10510 bytes of stack (the
//! derive put every variant's locals in one frame), and a spawned kernel
//! thread has 64 KiB: one that decoded an `fs` reply double faulted. It is
//! now read variant by variant (`reply_decode`), a few KiB at the most. A
//! thread of 32 KiB decodes every kind of reply, so a decoder whose frame
//! grows again crashes this test. The bound is half a kernel thread's stack:
//! a host's frames run larger than the kernel's (16 KiB overflowed on this
//! test's own thread set-up), so it holds the order of size, not the byte.

use fsproto::*;

const STACK: usize = 32 * 1024;

fn stat() -> Stat {
    Stat {
        kind: Kind::File,
        object: 1,
        size: 2,
        mtime: 3,
        crtime: 4,
        changed: 5,
    }
}

fn every_reply() -> Vec<Reply> {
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

#[test]
fn a_reply_decodes_on_a_32_kib_stack() {
    let replies = every_reply();
    let wire: Vec<Vec<u8>> = replies.iter().map(encode_reply).collect();
    let back = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            wire.iter()
                .map(|bytes| decode_reply(bytes))
                .collect::<Vec<_>>()
        })
        .unwrap()
        .join()
        .unwrap();
    for (reply, back) in replies.into_iter().zip(back) {
        assert_eq!(back, Ok(reply));
    }
}
