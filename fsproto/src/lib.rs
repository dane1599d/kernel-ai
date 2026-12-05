//! `kai-fs 1` (ADR 0004 §6): what a client sends on a `Dir` or `File` handle and
//! what the `fs` service answers, as CBOR `[version, body]` in one IPC message of
//! at most [`MAX_MESSAGE`], with at most [`MAX_DATA`] bytes of
//! file data in it. The variant and field numbers are ABI: a new field or
//! request bumps nothing old clients read; a changed meaning is `kai-fs 2`.
//!
//! The handle a request comes on says which object it is about (its badge) and
//! what it may do (its rights); the request never names either. A handle `fs`
//! hands back (from [`Request::Open`]) moves with the reply.

#![no_std]

extern crate alloc;

pub mod busy;
pub mod file;
mod reply_decode;

use alloc::string::String;
use alloc::vec::Vec;
use minicbor::{Decode, Decoder, Encode, Encoder};

/// The protocol version every message starts with.
pub const VERSION: u32 = 1;
/// Largest request or reply: one IPC message.
pub const MAX_MESSAGE: usize = 8192;
/// The most file data in one [`Request::Write`] or [`Reply::Data`].
pub const MAX_DATA: usize = 7 * 1024;
/// The most file data in one [`Request::ReadShm`] or [`Request::WriteShm`]:
/// 1 MiB, which an `Shm` moved with the request carries instead of the message.
pub const MAX_SHM_DATA: usize = 1 << 20;
/// The most names in one [`Reply::Listed`]: 24 of 255 bytes still fit.
pub const MAX_LIST: u32 = 24;
/// The most rows in one [`Reply::Changes`], [`Reply::History`] or
/// [`Reply::Restored`]. A longer Changes answer says so with `more`; a
/// Restored is also cut to one message ([`restored`]), and its restore has
/// landed whole whatever rows it leaves out.
pub const MAX_ROWS: u32 = 64;
/// The most path text in one [`Reply::Trash`]: items stop before it is passed,
/// and a single path longer than this is shown by its last this-many bytes.
pub const MAX_TRASH_TEXT: usize = 6 * 1024;
/// The most items in one [`Reply::Trash`].
pub const MAX_TRASH_ITEMS: usize = 32;

/// How [`Request::Open`] treats the last name of its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum How {
    /// It must exist.
    #[n(0)]
    Existing,
    /// A new empty file; refused if the name is taken (create never overwrites).
    #[n(1)]
    CreateFile,
    /// A new empty folder; refused if the name is taken.
    #[n(2)]
    Mkdir,
}

/// A request, sent on the handle it is about.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Request {
    /// On a `Dir`: the object at `path` beneath it, as a new handle with
    /// `rights` (at most the `Dir`'s). `..` never leaves the `Dir`.
    #[n(0)]
    Open {
        #[n(0)]
        path: String,
        #[n(1)]
        rights: u32,
        #[n(2)]
        how: How,
    },
    /// The object's [`Stat`]. Needs nothing beyond the handle.
    #[n(1)]
    Stat,
    /// On a `Dir`: up to `max` names after `after`. Needs ENUMERATE.
    #[n(2)]
    List {
        #[n(0)]
        after: Option<Cursor>,
        #[n(1)]
        max: u32,
    },
    /// On a `File`: `len` bytes from `off` (short at the end). Needs READ.
    #[n(3)]
    Read {
        #[n(0)]
        off: u64,
        #[n(1)]
        len: u32,
    },
    /// On a `File`: `data` at `off`. Needs WRITE.
    #[n(4)]
    Write {
        #[n(0)]
        off: u64,
        #[n(1)]
        #[cbor(with = "minicbor::bytes")]
        data: Vec<u8>,
    },
    /// On a `File`: cut or extend it to `size` bytes. Needs WRITE.
    #[n(5)]
    Truncate {
        #[n(0)]
        size: u64,
    },
    /// On a `Dir`: renames `from` to `to`, into the `Dir` handle moved with the
    /// request if there is one, else in this one. Needs DELETE here and CREATE
    /// on the destination; refused if `to` is taken.
    #[n(6)]
    Rename {
        #[n(0)]
        from: String,
        #[n(1)]
        to: String,
    },
    /// On a `Dir`: moves `name` to its volume's trash, beside `info.cbor`.
    /// Needs DELETE.
    #[n(7)]
    Trash {
        #[n(0)]
        name: String,
    },
    /// Opens action `action`: every change until [`Request::Commit`] is one
    /// commit with one undo record. Needs WRITE. One action at a time; another
    /// caller's change meanwhile is [`Error::Busy`].
    #[n(8)]
    Begin {
        #[n(0)]
        action: u64,
    },
    /// Commits the caller's action; answered once it is durable.
    #[n(9)]
    Commit,
    /// Drops the caller's action and everything in it.
    #[n(10)]
    Abort,
    /// Undoes the action committed as generation `txn` (its
    /// [`Reply::Committed`]) in this handle's volume, never over a later
    /// change, as an action of its own (`action`), so it can be undone too.
    /// Needs WRITE and DELETE.
    #[n(11)]
    Restore {
        #[n(0)]
        txn: u64,
        #[n(1)]
        action: u64,
    },
    /// The object's earlier versions, newest first. Needs READ.
    #[n(12)]
    History,
    /// The first page of [`Request::ChangesSince`], as [`Reply::Changes`]: for
    /// a caller that wants a glance, not to keep up. Needs ENUMERATE.
    #[n(13)]
    Changes {
        #[n(0)]
        since: u64,
    },
    /// Commits whatever is pending; answers the generation. Never inside an
    /// action, which only [`Request::Commit`] ends: [`Error::Invalid`] in the
    /// caller's own, [`Error::Busy`] in another caller's.
    #[n(14)]
    Sync,
    /// Free and total 4 KiB blocks.
    #[n(15)]
    Df,
    /// The generation the caller's open action will commit as, so a change can
    /// name its own commit in that commit (the shell's log line, P2 task 12).
    /// Only inside the caller's action: outside one it is [`Error::Invalid`],
    /// in another caller's [`Error::Busy`]. Begin's lock keeps it true.
    #[n(16)]
    Generation,
    /// On a `Dir`: what its volume's trash holds from beneath this `Dir`, oldest
    /// first, after item `after` ([`TrashItem::id`]). Needs ENUMERATE.
    #[n(17)]
    TrashList {
        #[n(0)]
        after: Option<u64>,
    },
    /// On a `Dir`: moves the newest trashed item that was at `path` (beneath
    /// this `Dir`, as [`TrashItem::path`]) back there. [`Error::Exists`] if the
    /// name was taken since; [`Error::NotFound`] if its folder is gone. Needs
    /// CREATE.
    #[n(18)]
    TrashRestore {
        #[n(0)]
        path: String,
    },
    /// On a `Dir`: removes for good everything its volume's trash holds from
    /// beneath this `Dir`; [`Reply::Emptied`] says how many. No undo brings it
    /// back. Needs DELETE.
    #[n(19)]
    EmptyTrash,
    /// An `update` snapshot of the `system` volume as it is now, committed:
    /// taken before a new slot's first boot, so the old slot can boot on it if
    /// the new one fails before it commits (ADR 0008 §10). Only on the `Dir`
    /// for `/system/updates` ([`kabi::fs::SYSTEM_UPDATES`]) with WRITE;
    /// Permission on any other handle. Never inside an action, as it commits on
    /// its own: Invalid in the caller's own, Busy in another's. `home` is never
    /// in it.
    #[n(20)]
    UpdateSnapshot,
    /// Makes `update` snapshot `id` the `system` volume's live tree again, and
    /// commits: the way back after a new slot failed before it committed. On
    /// the same handle as [`Request::UpdateSnapshot`], and like it never inside
    /// an action; Invalid for an id that is not an `update` snapshot.
    #[n(21)]
    UpdateRestore {
        #[n(0)]
        id: u64,
    },
    /// Drops `update` snapshot `id`, and commits: once its update committed,
    /// or `system` was restored from it, nothing needs it again and its blocks
    /// go to the GC. On the same handle as [`Request::UpdateSnapshot`], never
    /// inside an action; Invalid for an id that is not an `update` snapshot.
    #[n(22)]
    UpdateDrop {
        #[n(0)]
        id: u64,
    },
    /// Starts `name`, `<64 hex>.gguf`, as a sealed blob of `len` bytes in the
    /// model store (P4 task 10). Only on the `Dir` for the `models` volume's
    /// root ([`kabi::fs::MODELS_ROOT`]) with WRITE, and only inside the
    /// caller's own action, which holds one blob at a time.
    #[n(23)]
    SealedBegin {
        #[n(0)]
        name: String,
        #[n(1)]
        len: u64,
    },
    /// The blob's next bytes, at most [`MAX_DATA`].
    #[n(24)]
    SealedPush {
        #[n(0)]
        #[cbor(with = "minicbor::bytes")]
        data: Vec<u8>,
    },
    /// Ends the blob once every byte is in. `fs` hashes the bytes itself:
    /// their SHA-256 must be the one the name gives, else Invalid, and their
    /// FNV-1a64 is kept for the hint. The caller then commits its action.
    #[n(25)]
    SealedFinish,
    /// Removes sealed blob `name` from the model store, so its blocks can be
    /// used again: on the same handle as [`Request::SealedBegin`], never
    /// inside an action. The store's undo snapshots that still hold it are
    /// dropped, so no undo brings it back. Permission for the blob the
    /// hint names, the model the next boot maps: point the hint elsewhere
    /// first. Its blocks are reusable two commits after the GC pass it starts
    /// has run, as any freed block is, not at the reply. NotFound for no such blob; Invalid for a name that is not
    /// a blob's or a file that is not sealed; Busy while another caller's
    /// action holds `fs`. Number 30: #1031 takes 28 and 29.
    #[n(30)]
    SealedRemove {
        #[n(0)]
        name: String,
    },
    /// Points `kai-modelhint 1` at sealed blob `name`, or clears it with none,
    /// so the next boot maps that model, or none. On the same handle as
    /// [`Request::SealedBegin`], never inside an action: `fs` writes the hint
    /// in `kai-data`'s first block, outside the filesystem. Invalid for a name
    /// that is not a sealed blob of the store.
    #[n(26)]
    ModelHint {
        #[n(0)]
        name: Option<String>,
    },
    /// Sealed blob `name`'s length and the FNV-1a64 `fs` kept for it, which a
    /// hint for it would carry: [`Reply::Model`]. Read only, on the same
    /// handle as [`Request::SealedBegin`]; Invalid for a name that is not a
    /// sealed blob of the store.
    #[n(27)]
    ModelInfo {
        #[n(0)]
        name: String,
    },
    /// On a `File`, with one `Shm` moved in that maps read-write: up to `len`
    /// bytes from `off` into the start of the `Shm` (short at the end), at most
    /// [`MAX_SHM_DATA`] and the `Shm`'s size: [`Reply::Copied`]. Needs READ.
    /// Invalid with no `Shm`. An `fs` older than this request answers
    /// [`Error::BadRequest`], and the client sends [`Request::Read`] instead.
    #[n(28)]
    ReadShm {
        #[n(0)]
        off: u64,
        #[n(1)]
        len: u32,
    },
    /// On a `File`, with one `Shm` moved in that maps read-write: the first
    /// `len` bytes of the `Shm` at `off`, at most [`MAX_SHM_DATA`] and the
    /// `Shm`'s size, else Invalid: [`Reply::Done`]. Needs WRITE. Inside an
    /// action it joins the pending run as [`Request::Write`] does. An older
    /// `fs` answers [`Error::BadRequest`], as for [`Request::ReadShm`].
    #[n(29)]
    WriteShm {
        #[n(0)]
        off: u64,
        #[n(1)]
        len: u32,
    },
    /// [`Request::SealedPush`] with the blob's next `len` bytes in the start
    /// of one `Shm` moved in, up to [`MAX_SHM_DATA`] and the `Shm`'s size,
    /// else Invalid: [`Reply::Done`]. `fs` copies them out once, then hashes
    /// and writes that copy, so what it keeps is what it hashed. An older
    /// `fs` answers [`Error::BadRequest`], and the client pushes in messages.
    /// Number 31: 30 is #1117's SealedRemove.
    #[n(31)]
    SealedPushShm {
        #[n(0)]
        len: u32,
    },
    /// What a reader that keeps up (a search index) asks, a round at a time:
    /// the objects beneath this handle's folder (the whole volume on a
    /// volume's root) whose last committed change is in `(since, upto]`, in
    /// object order: [`Reply::ChangesPage`]. The first page has no `after`
    /// and sets the round's `upto`; each next page asks after
    /// `(upto, last row's object)`. The round over (`more` false), the next
    /// starts from `since = upto`: a change made during a round, an open
    /// action's once it commits, has a generation past `upto`, so it comes in
    /// the next. A trashed object lies beneath the trash, not where it was.
    /// Needs ENUMERATE. Number 32:
    /// 30 and 31 are other open PRs' (#1117, #1121).
    #[n(32)]
    ChangesSince {
        #[n(0)]
        since: u64,
        #[n(1)]
        after: Option<(u64, u64)>,
    },
    /// Drops every snapshot of the `memory` volume whose tree still holds
    /// object `object`, a forgotten record's, so no undo brings it back (ADR
    /// 0013 §3), and commits: [`Reply::Emptied`] counts the snapshots. Invalid
    /// for the root or an object still in the live tree, the trash included:
    /// only one gone for good is purged. Only on
    /// a handle in that volume (the [`Request::MemoryRoot`] handle or one opened
    /// beneath it), with DELETE; Permission on any other volume. Never inside an
    /// action: Invalid in the caller's own, Busy in another's. An `fs` older
    /// than this request answers [`Error::BadRequest`].
    #[n(33)]
    Purge {
        #[n(0)]
        object: u64,
    },
    /// The `memory` volume's root (ADR 0013 §3) as a new `Dir` handle, in
    /// [`Reply::Opened`], with the rights of the handle it was asked on as an
    /// [`Request::Open`] gives a `Dir`'s: those a `Dir` can carry, and the base
    /// ones (DUPLICATE, TRANSFER, INSPECT). Only on the
    /// `/system/state` `Dir` a process gets with the `state` capability
    /// ([`kabi::fs::SYSTEM_STATE`]), which only the shell's plan lines hold,
    /// and only from the caller named `shell`: Permission otherwise. The
    /// handle reaches that volume alone, and a call on it, or on any handle
    /// opened beneath it, from a caller not named `shell` is NotFound, not
    /// Permission, so no other process learns the volume is there. An older `fs` answers
    /// [`Error::BadRequest`].
    #[n(34)]
    MemoryRoot,
    /// On a `Dir` in the `memory` volume: removes for good the one trashed
    /// file `id` ([`TrashItem::id`]; a folder is Invalid, as a purge takes only
    /// the item's own object) from beneath it, then drops every
    /// snapshot of the volume that holds that item's object, as
    /// [`Request::Purge`] does, in one commit; [`Reply::Emptied`] counts the
    /// snapshots. The rest of the trash is left as it is, so other forgotten
    /// records keep their undo. NotFound for an id not in this `Dir`'s trash;
    /// Permission on any other volume or without DELETE; never inside an
    /// action, as for Purge. An older `fs` answers [`Error::BadRequest`].
    #[n(35)]
    TrashDrop {
        #[n(0)]
        id: u64,
    },
    /// On a `Dir`, with one `Dir` of this server's moved in (read by its badge,
    /// as for [`Request::Rename`]): where the moved one is, as a path relative
    /// to this one, in [`Reply::Within`] (`""` for this one itself), from its
    /// live parents now. The `search` service asks it on its own home folder's
    /// `Dir` about the one a caller sent with a query (S3c), so `fs`, not the
    /// caller, says which folder that is. Needs READ and ENUMERATE here and on
    /// the moved one (Permission). A moved handle `fs` did not issue is
    /// Permission; a closed one, a `File`, more than one, or none is Invalid,
    /// as is one on another volume; one from another disk's epoch, or not at
    /// or beneath this one, is NotFound, never part of a path (one in the
    /// trash is not beneath a folder, though it is beneath a volume's root).
    /// An `fs` older than this request answers [`Error::BadRequest`].
    #[n(36)]
    Within,
}

/// Where a listing goes on: the last name it gave, with its hash.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Cursor {
    #[n(0)]
    pub hash: u64,
    #[n(1)]
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Kind {
    #[n(0)]
    File,
    #[n(1)]
    Dir,
}

/// What [`Request::Stat`] tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Stat {
    #[n(0)]
    pub kind: Kind,
    /// Its object id in its volume.
    #[n(1)]
    pub object: u64,
    #[n(2)]
    pub size: u64,
    /// Nanoseconds since 1970.
    #[n(3)]
    pub mtime: u64,
    #[n(4)]
    pub crtime: u64,
    /// The generation that last changed it.
    #[n(5)]
    pub changed: u64,
}

/// One name in a folder.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Listing {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub kind: Kind,
    #[n(2)]
    pub object: u64,
}

/// What a restore did with one object (kaifs's `Outcome`).
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Outcome {
    #[n(0)]
    Back,
    #[n(1)]
    Moved {
        #[n(0)]
        name: String,
    },
    #[n(2)]
    Beside {
        #[n(0)]
        object: u64,
        #[n(1)]
        name: String,
    },
    #[n(3)]
    Removed,
    /// Left as it is; `folder` says whether it is a folder, which a later
    /// change that only added or removed a name in it leaves too.
    #[n(4)]
    Left {
        #[n(0)]
        folder: bool,
    },
}

/// One thing in the trash, as [`Request::TrashList`] tells it.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct TrashItem {
    /// Which item: its cursor for the next [`Request::TrashList`].
    #[n(0)]
    pub id: u64,
    /// Where it was, beneath the `Dir` asked.
    #[n(1)]
    pub path: String,
    #[n(2)]
    pub kind: Kind,
    /// When it was trashed, nanoseconds since 1970.
    #[n(3)]
    pub deleted: u64,
    /// The action that trashed it; 0 if none.
    #[n(4)]
    pub action: u64,
}

/// One earlier version of an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct Version {
    #[n(0)]
    pub snapshot: u64,
    #[n(1)]
    pub generation: u64,
    #[n(2)]
    pub stat: Stat,
}

/// Why a request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Error {
    /// No such object or name; also a badge whose object is gone.
    #[n(0)]
    NotFound,
    #[n(1)]
    Exists,
    #[n(2)]
    NotDir,
    #[n(3)]
    IsDir,
    #[n(4)]
    NotEmpty,
    /// A bad name, path, offset or length.
    #[n(5)]
    Invalid,
    /// The handle lacks the right the request needs.
    #[n(6)]
    Permission,
    /// Another caller's action is open.
    #[n(7)]
    Busy,
    #[n(8)]
    NoSpace,
    /// The disk cannot make writes durable, so `fs` serves it read-only.
    #[n(9)]
    ReadOnly,
    /// The disk failed or its contents did not verify; the action is dropped.
    #[n(10)]
    Io,
    /// A message `fs` cannot read: wrong version, bad CBOR or too large.
    #[n(11)]
    BadRequest,
    /// The caller's action was dropped without its asking: its pending run of
    /// writes failed to write out (no room, the disk), and none of its changes
    /// so far will land. On its own request, that request is answered this.
    /// On another caller's, which the owner never hears, every change of the
    /// owner's after it is refused this way until it sends Abort (answered
    /// Done) or Begin, so a change it meant for the action never lands
    /// outside it. A restarted `fs` answers it, with [`DropCause::Io`], to the
    /// first change of each caller that ran before it started (unless that
    /// change is a Begin or an Abort): the restart dropped any action it had.
    #[n(12)]
    Dropped(#[n(0)] DropCause),
}

/// Why an action was dropped ([`Error::Dropped`]), for the person's message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum DropCause {
    /// No room on the disk for its writes.
    #[n(0)]
    NoSpace,
    /// The disk failed, or what it holds did not verify.
    #[n(1)]
    Io,
}

impl Error {
    /// Whether this answer means `fs` dropped the caller's open action: only
    /// [`Error::Dropped`], whatever request it answers (a read that wrote out
    /// the pending run, a write, a commit). A client that keeps an action open
    /// across requests (the shell's line, `updated`'s download) forgets it and
    /// begins a new one, never writing on outside any. Decided on the decoded
    /// kind, never on a message's text, which may hold a path.
    pub fn ends_action(&self) -> bool {
        matches!(self, Error::Dropped(_))
    }
}

/// The answer to one request.
#[derive(Clone, Debug, PartialEq, Eq, Encode)]
pub enum Reply {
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

/// `[VERSION, body]` as bytes.
fn encode<T: Encode<()>>(body: &T) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    // Writing to a Vec cannot fail.
    let _ = e
        .array(2)
        .and_then(|e| e.u32(VERSION))
        .and_then(|e| e.encode(body));
    out
}

/// The body of `[VERSION, body]`, or [`Error::BadRequest`] for anything else:
/// another version, bad CBOR, trailing bytes or more than [`MAX_MESSAGE`].
fn decode<'b, T: Decode<'b, ()>>(bytes: &'b [u8]) -> Result<T, Error> {
    if bytes.len() > MAX_MESSAGE {
        return Err(Error::BadRequest);
    }
    let mut d = Decoder::new(bytes);
    let ok = d.array().ok() == Some(Some(2)) && d.u32().ok() == Some(VERSION);
    if !ok {
        return Err(Error::BadRequest);
    }
    let body = d.decode().map_err(|_| Error::BadRequest)?;
    if d.position() != bytes.len() {
        return Err(Error::BadRequest);
    }
    Ok(body)
}

pub fn encode_request(request: &Request) -> Vec<u8> {
    encode(request)
}

pub fn decode_request(bytes: &[u8]) -> Result<Request, Error> {
    decode(bytes)
}

pub fn encode_reply(reply: &Reply) -> Vec<u8> {
    encode(reply)
}

pub fn decode_reply(bytes: &[u8]) -> Result<Reply, Error> {
    decode(bytes)
}

/// [`Reply::Restored`] cut to one message. A restore commits before it
/// answers, so its answer must reach the caller whatever the names: rows go
/// in, at most [`MAX_ROWS`], while the encoded reply stays within
/// [`MAX_MESSAGE`]. A client counts the [`Outcome::Left`] rows to tell the
/// person what was not undone, and they are the shortest, so they come
/// first, after one row that is not Left, which shows something came back.
pub fn restored(rows: Vec<(u64, Outcome)>, generation: u64) -> Reply {
    let (left, mut rest): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|(_, o)| matches!(o, Outcome::Left { .. }));
    let first = (!rest.is_empty()).then(|| rest.remove(0));
    let empty = Reply::Restored {
        rows: Vec::new(),
        generation,
    };
    // The reply without rows, and a byte for the rows' length once it takes
    // two (24 rows or more).
    let mut size = encode(&empty).len() + 1;
    let mut kept = Vec::new();
    for row in first
        .into_iter()
        .chain(left)
        .chain(rest)
        .take(MAX_ROWS as usize)
    {
        let mut bytes = Vec::new();
        let _ = Encoder::new(&mut bytes).encode(&row);
        if size + bytes.len() > MAX_MESSAGE {
            break;
        }
        size += bytes.len();
        kept.push(row);
    }
    Reply::Restored {
        rows: kept,
        generation,
    }
}

#[cfg(test)]
mod tests;
