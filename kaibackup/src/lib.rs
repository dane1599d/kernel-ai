//! A versioned backup stream and the plan to restore it from. Sans-IO: the
//! writer emits bytes through a closure from calls the caller makes (so it
//! knows nothing of any file system), and the reader takes a [`Source`] it
//! reads at offsets. The stream is the adversary: every failure is a named
//! [`Error`], never a panic, and nothing is planned until all of it checked.
//!
//! # Format (version 1, little-endian)
//!
//! ```text
//! header   "KAIBKUP\0"  u16 version  u16 flags (0)
//! entry    u8 tag (1 dir, 2 file, 3 symlink)  u32 mode  i64 mtime
//!          u16 path length, path (UTF-8)
//!          file:    u64 size, then chunks until their lengths add up to it
//!          symlink: u16 target length, target
//! chunk    u32 length (1..=max_chunk)  data  [u8; 32] SHA-256 of the data
//! trailer  u8 0xFE  u64 entry count  [u8; 32] root
//! ```
//!
//! The root is the SHA-256 of every byte before the trailer's tag, so the
//! entries, the lengths and the chunk hashes are all under it.
//!
//! # Paths and links
//!
//! Paths are relative, `/`-separated, each name 1..=255 bytes, never `.` or
//! `..`, with no NUL, `\` or control character. Every entry's parent (if it
//! has one) is a directory entry earlier in the stream; so nothing is under
//! a file, nothing is reached through a symlink, and a path is not listed
//! twice (names are compared exactly; a target that folds case is the
//! restorer's to refuse). A symlink's target is relative with the same
//! names, except that it may start with `..` names, no more of them than the
//! symlink's directory is deep: since every directory on the way is a real
//! one, and nothing after the `..` names is `..`, a target cannot leave the
//! restored tree however the links chain. Modes are the low 12 bits.
//!
//! # Restoring safely
//!
//! The plan's paths are safe to join to a restore root only if the restorer
//! follows these rules (the crate's checks compare names exactly, with an
//! ASCII fold on by default; a file system that folds more, or normalizes
//! Unicode, can make two of them one):
//!
//! * restore into an empty root, and refuse an entry whose name, folded as
//!   the target file system folds, equals an earlier entry's. Else on a
//!   case-insensitive file system `a/L` -> `..` and the directory `a/l` are
//!   one name, and `a/l/x` lands outside the root;
//! * create each entry without following links, with "exists" fatal
//!   (`mkdirat`, `openat` with `O_CREAT|O_EXCL|O_NOFOLLOW`, or
//!   `RESOLVE_BENEATH`), never `create_dir_all`;
//! * mask the set-id bits (`0o6000`) unless the stream is trusted, and apply
//!   directory modes and mtimes after their children (the plan is in stream
//!   order, and a `0o555` directory comes before its files);
//! * write a file's data to a temporary file and rename it when
//!   `read_file` returns `Ok`;
//! * the root hash is what ties the stream together: keep it, or sign it,
//!   apart from the stream ([`Plan::root`], [`Encoder::finish`]); a stream
//!   that is rewritten whole with a new root is valid.
//!
//! # Restoring
//!
//! [`verify`] reads the whole stream: header, entries, each chunk's hash,
//! sizes against chunk lengths, the trailer's count and root, and no byte
//! after it. It returns a [`Plan`] only if all of that holds. [`Plan::read_file`]
//! then gives a file's data chunk by chunk, checking each hash again (the
//! source may have changed since). Limits ([`Limits`]) bound the entry
//! count, the sizes and the memory; a count or size over them is refused
//! before anything is allocated for it.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod read;
mod rules;
mod write;

pub use read::{Entry, Kind, Plan, ReadError, Source, verify};
pub use write::Encoder;

pub const MAGIC: [u8; 8] = *b"KAIBKUP\0";
pub const VERSION: u16 = 1;

/// Ceilings, for both writing and reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_entries: u64,
    /// Bytes of one path or target (at most 65535, the length fields' size).
    pub max_path: usize,
    /// Bytes of all paths and targets together.
    pub max_path_bytes: u64,
    /// Bytes of one chunk (also the writer's chunk size and the reader's buffer).
    pub max_chunk: u32,
    pub max_file: u64,
    /// Bytes of all file data together.
    pub max_total: u64,
    /// Refuse a path that equals an earlier one when ASCII letters are folded
    /// (as [`Error::Duplicate`]). On by default. It does not cover other
    /// folding or Unicode normalization: see "Restoring safely". The encoder
    /// and the reader must agree: `README` and `readme` in one directory are
    /// two names only with `fold_case: false` on both sides (a stream the
    /// encoder wrote that way is a `Duplicate` to a reader that folds).
    pub fold_case: bool,
}

impl Limits {
    pub(crate) fn path_cap(&self) -> usize {
        self.max_path.min(usize::from(u16::MAX))
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_entries: 1 << 20,
            max_path: 4096,
            max_path_bytes: 64 << 20,
            max_chunk: 1 << 20,
            max_file: 1 << 40,
            max_total: 1 << 44,
            fold_case: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Truncated,
    BadMagic,
    UnknownVersion(u16),
    BadFlags,
    BadTag(u8),
    BadMode,
    BadPath,
    BadTarget,
    Duplicate,
    MissingParent,
    UnderFile,
    ThroughSymlink,
    TooManyEntries,
    PathBytes,
    FileTooBig,
    TotalTooBig,
    BadChunk,
    /// The chunks of a file do not add up to its size.
    SizeMismatch,
    ChunkHash,
    /// [`Plan::read_file`]: the source is not what [`verify`] read.
    Changed,
    /// [`Plan::read_file`]: not the index of a file.
    BadIndex,
    CountMismatch,
    RootMismatch,
    TrailingBytes,
    /// The [`Source`] failed.
    Source,
    /// Writer: a file is still open, or the stream is finished.
    Order,
}
