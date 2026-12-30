//! `Reply`'s encoder, by hand, as `reply_decode` is its decoder. The derived
//! one is a single function holding every variant's locals, and in a debug
//! build (no stack slot is shared) its frame was about 18 KiB. Here each
//! variant is written by a function of its own that is never inlined, so an
//! encode holds one variant's locals at a time. The wire is the derive's, byte
//! for byte: an array of the variant's number and a body, the body an array of
//! the fields by number (the bodies below are derived, over borrowed fields).

use crate::{Cursor, Error, Listing, Outcome, Reply, Stat, TrashItem, Version};
use alloc::string::String;
use alloc::vec::Vec;
use minicbor::encode::{Error as EncodeError, Write};
use minicbor::{Encode, Encoder};

type Done<W> = Result<(), EncodeError<<W as Write>::Error>>;

impl<C> Encode<C> for Reply {
    fn encode<W: Write>(&self, e: &mut Encoder<W>, _: &mut C) -> Done<W> {
        match self {
            Reply::Done => done(e),
            Reply::Opened(stat, badge) => opened(e, stat, *badge),
            Reply::Stat(stat) => stat_(e, stat),
            Reply::Listed { names, more } => listed(e, names, more),
            Reply::Data(data) => data_(e, data),
            Reply::Committed { generation } => committed(e, *generation),
            Reply::Restored { rows, generation } => restored(e, rows, *generation),
            Reply::History(versions) => history(e, versions),
            Reply::Changes { rows, more } => changes(e, rows, *more),
            Reply::Space { free, total } => space(e, *free, *total),
            Reply::Failed(error) => failed(e, error),
            Reply::Generation { generation } => generation_(e, *generation),
            Reply::Trash { items, more, now } => trash(e, items, *more, *now),
            Reply::Emptied { count } => emptied(e, *count),
            Reply::Snapshot { id, generation } => snapshot(e, *id, *generation),
            Reply::Model { len, fnv } => model(e, *len, *fnv),
            Reply::Copied { len } => copied(e, *len),
            Reply::ChangesPage {
                rows,
                more,
                upto,
                fallbacks,
            } => changes_page(e, rows, *more, *upto, *fallbacks),
            Reply::Within { path } => within(e, path),
        }
    }
}

/// `[number, body]`.
fn put<W: Write, B: Encode<()>>(e: &mut Encoder<W>, number: u32, body: &B) -> Done<W> {
    e.array(2)?.u32(number)?;
    body.encode(e, &mut ())
}

#[inline(never)]
fn done<W: Write>(e: &mut Encoder<W>) -> Done<W> {
    e.array(2)?.u32(0)?.array(0)?;
    Ok(())
}

#[derive(Encode)]
struct Opened<'a> {
    #[n(0)]
    stat: &'a Stat,
    #[n(1)]
    badge: u64,
}

#[inline(never)]
fn opened<W: Write>(e: &mut Encoder<W>, stat: &Stat, badge: u64) -> Done<W> {
    put(e, 1, &Opened { stat, badge })
}

#[derive(Encode)]
struct StatBody<'a> {
    #[n(0)]
    stat: &'a Stat,
}

#[inline(never)]
fn stat_<W: Write>(e: &mut Encoder<W>, stat: &Stat) -> Done<W> {
    put(e, 2, &StatBody { stat })
}

#[derive(Encode)]
struct Listed<'a> {
    #[n(0)]
    names: &'a Vec<Listing>,
    #[n(1)]
    more: &'a Option<Cursor>,
}

#[inline(never)]
fn listed<W: Write>(e: &mut Encoder<W>, names: &Vec<Listing>, more: &Option<Cursor>) -> Done<W> {
    put(e, 3, &Listed { names, more })
}

#[derive(Encode)]
struct DataBody<'a> {
    #[n(0)]
    #[cbor(with = "minicbor::bytes")]
    data: &'a Vec<u8>,
}

#[inline(never)]
fn data_<W: Write>(e: &mut Encoder<W>, data: &Vec<u8>) -> Done<W> {
    put(e, 4, &DataBody { data })
}

#[derive(Encode)]
struct Committed {
    #[n(0)]
    generation: u64,
}

#[inline(never)]
fn committed<W: Write>(e: &mut Encoder<W>, generation: u64) -> Done<W> {
    put(e, 5, &Committed { generation })
}

#[derive(Encode)]
struct Restored<'a> {
    #[n(0)]
    rows: &'a Vec<(u64, Outcome)>,
    #[n(1)]
    generation: u64,
}

#[inline(never)]
fn restored<W: Write>(e: &mut Encoder<W>, rows: &Vec<(u64, Outcome)>, generation: u64) -> Done<W> {
    put(e, 6, &Restored { rows, generation })
}

#[derive(Encode)]
struct HistoryBody<'a> {
    #[n(0)]
    versions: &'a Vec<Version>,
}

#[inline(never)]
fn history<W: Write>(e: &mut Encoder<W>, versions: &Vec<Version>) -> Done<W> {
    put(e, 7, &HistoryBody { versions })
}

#[derive(Encode)]
struct Changes<'a> {
    #[n(0)]
    rows: &'a Vec<Stat>,
    #[n(1)]
    more: bool,
}

#[inline(never)]
fn changes<W: Write>(e: &mut Encoder<W>, rows: &Vec<Stat>, more: bool) -> Done<W> {
    put(e, 8, &Changes { rows, more })
}

#[derive(Encode)]
struct Space {
    #[n(0)]
    free: u64,
    #[n(1)]
    total: u64,
}

#[inline(never)]
fn space<W: Write>(e: &mut Encoder<W>, free: u64, total: u64) -> Done<W> {
    put(e, 9, &Space { free, total })
}

#[derive(Encode)]
struct FailedBody<'a> {
    #[n(0)]
    error: &'a Error,
}

#[inline(never)]
fn failed<W: Write>(e: &mut Encoder<W>, error: &Error) -> Done<W> {
    put(e, 10, &FailedBody { error })
}

#[derive(Encode)]
struct Generation {
    #[n(0)]
    generation: u64,
}

#[inline(never)]
fn generation_<W: Write>(e: &mut Encoder<W>, generation: u64) -> Done<W> {
    put(e, 11, &Generation { generation })
}

#[derive(Encode)]
struct Trash<'a> {
    #[n(0)]
    items: &'a Vec<TrashItem>,
    #[n(1)]
    more: bool,
    #[n(2)]
    now: u64,
}

#[inline(never)]
fn trash<W: Write>(e: &mut Encoder<W>, items: &Vec<TrashItem>, more: bool, now: u64) -> Done<W> {
    put(e, 12, &Trash { items, more, now })
}

#[derive(Encode)]
struct Emptied {
    #[n(0)]
    count: u64,
}

#[inline(never)]
fn emptied<W: Write>(e: &mut Encoder<W>, count: u64) -> Done<W> {
    put(e, 13, &Emptied { count })
}

#[derive(Encode)]
struct Snapshot {
    #[n(0)]
    id: u64,
    #[n(1)]
    generation: u64,
}

#[inline(never)]
fn snapshot<W: Write>(e: &mut Encoder<W>, id: u64, generation: u64) -> Done<W> {
    put(e, 14, &Snapshot { id, generation })
}

#[derive(Encode)]
struct Model {
    #[n(0)]
    len: u64,
    #[n(1)]
    fnv: u64,
}

#[inline(never)]
fn model<W: Write>(e: &mut Encoder<W>, len: u64, fnv: u64) -> Done<W> {
    put(e, 15, &Model { len, fnv })
}

#[derive(Encode)]
struct Copied {
    #[n(0)]
    len: u64,
}

#[inline(never)]
fn copied<W: Write>(e: &mut Encoder<W>, len: u64) -> Done<W> {
    put(e, 16, &Copied { len })
}

#[derive(Encode)]
struct ChangesPage<'a> {
    #[n(0)]
    rows: &'a Vec<Stat>,
    #[n(1)]
    more: bool,
    #[n(2)]
    upto: u64,
    #[n(3)]
    fallbacks: u64,
}

#[inline(never)]
fn changes_page<W: Write>(
    e: &mut Encoder<W>,
    rows: &Vec<Stat>,
    more: bool,
    upto: u64,
    fallbacks: u64,
) -> Done<W> {
    put(
        e,
        17,
        &ChangesPage {
            rows,
            more,
            upto,
            fallbacks,
        },
    )
}

#[derive(Encode)]
struct Within<'a> {
    #[n(0)]
    path: &'a String,
}

#[inline(never)]
fn within<W: Write>(e: &mut Encoder<W>, path: &String) -> Done<W> {
    put(e, 18, &Within { path })
}
