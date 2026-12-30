//! The hand-written `Reply` decoder against the derive it replaced: `OldReply`
//! is the old enum, derived, with the same field numbers, and a seeded set of
//! mutated and cut encodings of every kind of reply must be read the same by
//! both: both fail or both give the same value. And the hand-written encoder
//! against the derived one: the same bytes for every value both can hold.

mod common;

use common::{every_reply, number};
use fsproto::*;
use minicbor::{Decode, Encode};

#[derive(Debug, Decode, Encode)]
#[allow(dead_code)] // read through `Debug`, to compare
enum OldReply {
    /// Done, and durable if it changed anything outside an action.
    #[n(0)]
    Done,
    /// [`Request::Open`]'s object and the badge of the handle that moves with
    /// this reply. The badge is `fs`'s own naming, of use only to the kernel,
    /// which takes no handles; it grants nothing.
    #[n(1)]
    Opened(#[n(0)] Stat, #[n(1)] u64),
    #[n(2)]
    Stat(#[n(0)] Stat),
    /// Names, and where to go on if there are more.
    #[n(3)]
    Listed {
        #[n(0)]
        names: Vec<Listing>,
        #[n(1)]
        more: Option<Cursor>,
    },
    #[n(4)]
    Data(
        #[n(0)]
        #[cbor(with = "minicbor::bytes")]
        Vec<u8>,
    ),
    /// The commit that made a change durable.
    #[n(5)]
    Committed {
        #[n(0)]
        generation: u64,
    },
    /// [`Request::Restore`]'s answer: what it did with each object, as many
    /// rows as fit ([`restored`]), and the commit that holds it.
    #[n(6)]
    Restored {
        #[n(0)]
        rows: Vec<(u64, Outcome)>,
        #[n(1)]
        generation: u64,
    },
    #[n(7)]
    History(#[n(0)] Vec<Version>),
    /// Changed objects in `(changed, object)` order, and whether there were
    /// more than fit.
    #[n(8)]
    Changes {
        #[n(0)]
        rows: Vec<Stat>,
        #[n(1)]
        more: bool,
    },
    #[n(9)]
    Space {
        #[n(0)]
        free: u64,
        #[n(1)]
        total: u64,
    },
    #[n(10)]
    Failed(#[n(0)] Error),
    /// [`Request::Generation`]'s answer.
    #[n(11)]
    Generation {
        #[n(0)]
        generation: u64,
    },
    /// Trashed items, whether more follow the last, and `fs`'s clock at the
    /// call, on [`TrashItem::deleted`]'s clock: an item's age is `now -
    /// deleted`, whatever the wall clock says. It never goes behind what `fs`
    /// last committed; a list commits nothing. `now` is new; a client built
    /// before it skips it, as minicbor skips a field it does not know.
    #[n(12)]
    Trash {
        #[n(0)]
        items: Vec<TrashItem>,
        #[n(1)]
        more: bool,
        #[n(2)]
        now: u64,
    },
    /// [`Request::EmptyTrash`]'s answer: how many items went for good; a
    /// [`Request::Purge`]'s, how many snapshots.
    #[n(13)]
    Emptied {
        #[n(0)]
        count: u64,
    },
    /// [`Request::UpdateSnapshot`]'s answer: the snapshot, and the commit that
    /// holds it.
    #[n(14)]
    Snapshot {
        #[n(0)]
        id: u64,
        #[n(1)]
        generation: u64,
    },
    /// [`Request::ModelInfo`]'s answer.
    #[n(15)]
    Model {
        #[n(0)]
        len: u64,
        #[n(1)]
        fnv: u64,
    },
    /// [`Request::ReadShm`]'s answer: how many bytes are in the `Shm`.
    #[n(16)]
    Copied {
        #[n(0)]
        len: u64,
    },
    /// A page of [`Request::ChangesSince`]: its rows, in object order, whether
    /// more follow (the next page asks after `(upto, last row's object)`), the
    /// round's `upto` (once `more` is false, the `since` of the next round),
    /// and how often the disk's state went back (a fallback mount, a restored
    /// update snapshot). When that count differs from the
    /// last one a reader saw, commits it read may have been undone, and it
    /// reads everything again from 0. Number 17: 16 is [`Reply::Copied`].
    #[n(17)]
    ChangesPage {
        #[n(0)]
        rows: Vec<Stat>,
        #[n(1)]
        more: bool,
        #[n(2)]
        upto: u64,
        #[n(3)]
        fallbacks: u64,
    },
    /// [`Request::Within`]'s answer: the moved `Dir`'s path relative to the
    /// one it was asked on, `""` for that one itself, else names joined by `/`.
    /// Number 18: 17 is [`Reply::ChangesPage`].
    #[n(18)]
    Within {
        #[n(0)]
        path: String,
    },
}

/// The twin's value as the real enum's `Debug` writes it.
fn same(old: &OldReply) -> String {
    format!("{old:?}").replacen("OldReply", "Reply", 1)
}

#[test]
fn every_kind_of_reply_is_in_the_list_once_and_its_number_is_on_the_wire() {
    let replies = every_reply();
    let mut numbers: Vec<u32> = replies.iter().map(number).collect();
    numbers.sort_unstable();
    let all: Vec<u32> = (0..replies.len() as u32).collect();
    assert_eq!(numbers, all, "one of each variant number, none missing");
    for reply in &replies {
        // An array of two, then the variant's number (under 24, so one byte).
        let mut bytes = Vec::new();
        minicbor::encode(reply, &mut bytes).unwrap();
        assert_eq!(bytes[..2], [0x82, number(reply) as u8], "{reply:?}");
    }
}

#[test]
fn the_hand_written_decoder_reads_as_the_derive_did() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut ok = 0;
    for reply in every_reply() {
        let mut bytes = Vec::new();
        minicbor::encode(&reply, &mut bytes).unwrap();
        for _ in 0..1000 {
            let mut m = bytes.clone();
            for _ in 0..1 + next() % 3 {
                let at = next() as usize % m.len();
                m[at] = next() as u8;
            }
            if next() % 4 == 0 {
                m.truncate(next() as usize % (m.len() + 1));
            }
            let new = minicbor::decode::<Reply>(&m);
            let old = minicbor::decode::<OldReply>(&m);
            match (&new, &old) {
                (Ok(new), Ok(old)) => {
                    assert_eq!(format!("{new:?}"), same(old), "{m:?}");
                    ok += 1;
                }
                (Err(_), Err(_)) => {}
                _ => panic!("{m:?}\nnew {new:?}\nold {old:?}"),
            }
        }
        // The unmutated encoding, too.
        assert_eq!(minicbor::decode::<Reply>(&bytes).unwrap(), reply);
    }
    assert!(
        ok > 500,
        "{ok} mutated messages still decoded: the set is too hostile to say"
    );
}

/// The derived encoder's bytes for what `old` holds.
fn old_bytes(old: &OldReply) -> Vec<u8> {
    let mut out = Vec::new();
    minicbor::encode(old, &mut out).unwrap();
    out
}

#[test]
fn the_hand_written_encoder_writes_what_the_derive_did() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut checked = 0;
    for reply in every_reply() {
        let mut bytes = Vec::new();
        minicbor::encode(&reply, &mut bytes).unwrap();
        // The derive's own reading of this wire, written again by the derive.
        let old: OldReply = minicbor::decode(&bytes).unwrap();
        assert_eq!(bytes, old_bytes(&old), "{reply:?}");
        checked += 1;
        // Values the mutated wire still holds: longer lists, other numbers, a
        // missing option, whichever the derive reads.
        for _ in 0..1000 {
            let mut m = bytes.clone();
            for _ in 0..1 + next() % 3 {
                let at = next() as usize % m.len();
                m[at] = next() as u8;
            }
            let (Ok(new), Ok(old)) = (
                minicbor::decode::<Reply>(&m),
                minicbor::decode::<OldReply>(&m),
            ) else {
                continue;
            };
            let mut out = Vec::new();
            minicbor::encode(&new, &mut out).unwrap();
            assert_eq!(out, old_bytes(&old), "{m:?}");
            checked += 1;
        }
    }
    assert!(checked > 100, "{checked}");
}
