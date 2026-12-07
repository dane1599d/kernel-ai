//! `Reply`'s decoder, by hand. The derived one is a single function holding
//! every variant's locals, and in a debug build (no stack slot is shared) its
//! frame was 0x10510 bytes: more than a spawned kernel thread's 64 KiB stack.
//! Here each variant is read by a function of its own that is never inlined,
//! so a decode holds one variant's locals at a time. The wire is the
//! derive's: an array of the variant's number and a body, the body an array
//! of the fields by number (the bodies below are derived, so an unknown field
//! is skipped and a missing one is an error, as before).

use crate::{Cursor, Error, Listing, Outcome, Reply, Stat, TrashItem, Version};
use alloc::string::String;
use alloc::vec::Vec;
use minicbor::decode::Error as DecodeError;
use minicbor::{Decode, Decoder};

impl<'b, C> Decode<'b, C> for Reply {
    fn decode(d: &mut Decoder<'b>, _: &mut C) -> Result<Self, DecodeError> {
        let len = d.array()?;
        if len.is_some_and(|len| len != 2) {
            return Err(DecodeError::message("expected enum (2-element array)"));
        }
        let at = d.position();
        let reply = match d.u32()? {
            0 => unit(d, Reply::Done),
            1 => opened(d),
            2 => stat(d),
            3 => listed(d),
            4 => data(d),
            5 => committed(d),
            6 => restored(d),
            7 => history(d),
            8 => changes(d),
            9 => space(d),
            10 => failed(d),
            11 => generation(d),
            12 => trash(d),
            13 => emptied(d),
            14 => snapshot(d),
            15 => model(d),
            16 => copied(d),
            17 => changes_page(d),
            18 => within(d),
            n => Err(DecodeError::unknown_variant(i64::from(n)).at(at)),
        }?;
        if len.is_none() && d.datatype()? != minicbor::data::Type::Break {
            return Err(DecodeError::message("expected end of the indefinite array"));
        }
        if len.is_none() {
            d.skip()?;
        }
        Ok(reply)
    }
}

fn unit(d: &mut Decoder<'_>, reply: Reply) -> Result<Reply, DecodeError> {
    d.skip()?;
    Ok(reply)
}

/// A variant's body: the array of its fields, read as `B`.
fn body<'b, B: Decode<'b, ()>>(d: &mut Decoder<'b>) -> Result<B, DecodeError> {
    B::decode(d, &mut ())
}

#[derive(Decode)]
struct Opened {
    #[n(0)]
    stat: Stat,
    #[n(1)]
    badge: u64,
}

#[inline(never)]
fn opened(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Opened { stat, badge } = body(d)?;
    Ok(Reply::Opened(stat, badge))
}

#[derive(Decode)]
struct StatBody {
    #[n(0)]
    stat: Stat,
}

#[inline(never)]
fn stat(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let StatBody { stat } = body(d)?;
    Ok(Reply::Stat(stat))
}

#[derive(Decode)]
struct Listed {
    #[n(0)]
    names: Vec<Listing>,
    #[n(1)]
    more: Option<Cursor>,
}

#[inline(never)]
fn listed(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Listed { names, more } = body(d)?;
    Ok(Reply::Listed { names, more })
}

#[derive(Decode)]
struct DataBody {
    #[n(0)]
    #[cbor(with = "minicbor::bytes")]
    data: Vec<u8>,
}

#[inline(never)]
fn data(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let DataBody { data } = body(d)?;
    Ok(Reply::Data(data))
}

#[derive(Decode)]
struct Committed {
    #[n(0)]
    generation: u64,
}

#[inline(never)]
fn committed(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Committed { generation } = body(d)?;
    Ok(Reply::Committed { generation })
}

#[derive(Decode)]
struct Restored {
    #[n(0)]
    rows: Vec<(u64, Outcome)>,
    #[n(1)]
    generation: u64,
}

#[inline(never)]
fn restored(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Restored { rows, generation } = body(d)?;
    Ok(Reply::Restored { rows, generation })
}

#[derive(Decode)]
struct HistoryBody {
    #[n(0)]
    versions: Vec<Version>,
}

#[inline(never)]
fn history(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let HistoryBody { versions } = body(d)?;
    Ok(Reply::History(versions))
}

#[derive(Decode)]
struct Changes {
    #[n(0)]
    rows: Vec<Stat>,
    #[n(1)]
    more: bool,
}

#[inline(never)]
fn changes(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Changes { rows, more } = body(d)?;
    Ok(Reply::Changes { rows, more })
}

#[derive(Decode)]
struct Space {
    #[n(0)]
    free: u64,
    #[n(1)]
    total: u64,
}

#[inline(never)]
fn space(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Space { free, total } = body(d)?;
    Ok(Reply::Space { free, total })
}

#[derive(Decode)]
struct FailedBody {
    #[n(0)]
    error: Error,
}

#[inline(never)]
fn failed(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let FailedBody { error } = body(d)?;
    Ok(Reply::Failed(error))
}

#[derive(Decode)]
struct Generation {
    #[n(0)]
    generation: u64,
}

#[inline(never)]
fn generation(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Generation { generation } = body(d)?;
    Ok(Reply::Generation { generation })
}

#[derive(Decode)]
struct Trash {
    #[n(0)]
    items: Vec<TrashItem>,
    #[n(1)]
    more: bool,
    #[n(2)]
    now: u64,
}

#[inline(never)]
fn trash(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Trash { items, more, now } = body(d)?;
    Ok(Reply::Trash { items, more, now })
}

#[derive(Decode)]
struct Emptied {
    #[n(0)]
    count: u64,
}

#[inline(never)]
fn emptied(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Emptied { count } = body(d)?;
    Ok(Reply::Emptied { count })
}

#[derive(Decode)]
struct Snapshot {
    #[n(0)]
    id: u64,
    #[n(1)]
    generation: u64,
}

#[inline(never)]
fn snapshot(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Snapshot { id, generation } = body(d)?;
    Ok(Reply::Snapshot { id, generation })
}

#[derive(Decode)]
struct Model {
    #[n(0)]
    len: u64,
    #[n(1)]
    fnv: u64,
}

#[inline(never)]
fn model(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Model { len, fnv } = body(d)?;
    Ok(Reply::Model { len, fnv })
}

#[derive(Decode)]
struct Copied {
    #[n(0)]
    len: u64,
}

#[inline(never)]
fn copied(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Copied { len } = body(d)?;
    Ok(Reply::Copied { len })
}

#[derive(Decode)]
struct ChangesPage {
    #[n(0)]
    rows: Vec<Stat>,
    #[n(1)]
    more: bool,
    #[n(2)]
    upto: u64,
    #[n(3)]
    fallbacks: u64,
}

#[inline(never)]
fn changes_page(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let ChangesPage {
        rows,
        more,
        upto,
        fallbacks,
    } = body(d)?;
    Ok(Reply::ChangesPage {
        rows,
        more,
        upto,
        fallbacks,
    })
}

#[derive(Decode)]
struct Within {
    #[n(0)]
    path: String,
}

#[inline(never)]
fn within(d: &mut Decoder<'_>) -> Result<Reply, DecodeError> {
    let Within { path } = body(d)?;
    Ok(Reply::Within { path })
}
