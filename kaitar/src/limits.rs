//! The ceilings an archive must keep within, and why one was refused.

use core::fmt;

/// What an archive may hold. [`Limits::default`] is Files' choice, kaizip's
/// numbers and a cap on pax headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most entries, folders included (a pax global header counts).
    pub max_entries: usize,
    /// The largest file.
    pub max_entry: u64,
    /// The most bytes all files hold together.
    pub max_total: u64,
    /// The most a .tar.gz may inflate: the tar's bytes over the gzip's, once
    /// past [`Limits::ratio_floor`].
    pub max_ratio: u64,
    /// The size up to which a .tar.gz may inflate any amount.
    pub ratio_floor: u64,
    /// The most parts a name may have.
    pub max_depth: usize,
    /// The longest pax header (all its records), in bytes.
    pub max_pax: u64,
}

impl Default for Limits {
    /// 10,000 entries; 1 GiB a file and 4 GiB in all; at most 250 times
    /// inflated past 1 MiB; 32 deep; 64 KiB of pax records an entry.
    fn default() -> Self {
        let zip = kaizip::Limits::default();
        Self {
            max_entries: zip.max_entries,
            max_entry: zip.max_entry,
            max_total: zip.max_total,
            max_ratio: zip.max_ratio,
            ratio_floor: zip.ratio_floor,
            max_depth: zip.max_depth,
            max_pax: 64 << 10,
        }
    }
}

/// Why an archive was refused. Each says what in words a person may read,
/// with the entry's name where there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Not a ustar, pax or GNU tar archive (a header with another magic).
    NotTar(&'static str),
    /// A .tar.gz whose gzip stream is damaged: its header, its deflate data,
    /// its CRC-32 or size, or bytes after it.
    Gzip(&'static str),
    /// The archive ends inside a header or a file's data, or before the
    /// zero block that ends it.
    Truncated,
    /// A header whose checksum is wrong; where it starts in the tar.
    Checksum { at: u64 },
    /// A number field that is not a plain octal number: negative, in
    /// base-256, or not octal.
    Number {
        name: String,
        field: &'static str,
        why: &'static str,
    },
    /// A pax `size` that is not the size in the entry's own header.
    PaxSize { name: String },
    /// A pax header that cannot be read, is too long, or sets what is
    /// refused (a global path or size, a sparse file).
    Pax { why: &'static str },
    /// GNU long names and pax headers that do not lead to one entry: two of
    /// a kind in a row (a chain), both a long name and a pax path, or one at
    /// the end with no entry.
    Chain { why: &'static str },
    /// More entries than [`Limits::max_entries`].
    TooManyEntries { count: usize, max: usize },
    /// A file, or all of them together, over the size limits.
    TooLarge { name: String, size: u64, max: u64 },
    /// A .tar.gz that inflates more than [`Limits::max_ratio`] times.
    Ratio,
    /// A name that could reach outside the folder, or is not a plain name.
    Name { name: String, why: &'static str },
    /// Two entries with one name, or a file with entries under it.
    Duplicate { name: String },
    /// A link, device, FIFO, sparse file or other entry that is not a file
    /// or a folder.
    Special { name: String, kind: &'static str },
    /// A folder that says it holds data.
    Damaged { name: String, why: &'static str },
    /// A mode, time or link target given to the writer that cannot be
    /// stored ([`Maker`](crate::Maker)).
    Field {
        name: String,
        field: &'static str,
        why: &'static str,
    },
    /// The writer's data ended before the size it was told: `got` bytes
    /// came.
    DataShort { name: String, size: u64, got: u64 },
    /// The writer's data went on past the size it was told.
    DataLong { name: String, size: u64 },
    /// Where it was being extracted to, or written to, failed.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotTar(why) => write!(f, "this is not a tar file that can be read ({why})"),
            Error::Gzip(why) => write!(f, "its gzip compression is damaged: {why}"),
            Error::Truncated => write!(f, "it is cut short"),
            Error::Checksum { at } => write!(f, "the header at byte {at} is damaged"),
            Error::Number { name, field, why } => {
                write!(f, "{name}'s {field} cannot be read: {why}")
            }
            Error::PaxSize { name } => write!(f, "{name} gives two different sizes"),
            Error::Pax { why } => write!(f, "its extended headers cannot be read: {why}"),
            Error::Chain { why } => write!(f, "its long names are damaged: {why}"),
            Error::TooManyEntries { count, max } => {
                write!(f, "it holds {count} items, more than the {max} allowed")
            }
            Error::TooLarge { name, size, max } => {
                write!(
                    f,
                    "{name} would be {size} bytes, more than the {max} allowed"
                )
            }
            Error::Ratio => write!(
                f,
                "it would grow far larger than it is packed: it may be a bomb"
            ),
            Error::Name { name, why } => write!(f, "the name {name:?} is refused: {why}"),
            Error::Duplicate { name } => write!(f, "{name} is in it twice"),
            Error::Special { name, kind } => write!(f, "{name} is {kind}, which is not opened"),
            Error::Damaged { name, why } => write!(f, "{name} is damaged: {why}"),
            Error::Field { name, field, why } => {
                write!(f, "{name}'s {field} cannot be written: {why}")
            }
            Error::DataShort { name, size, got } => {
                write!(
                    f,
                    "{name} was to be {size} bytes but its data ended at {got}"
                )
            }
            Error::DataLong { name, size } => {
                write!(f, "{name} was to be {size} bytes but its data goes on")
            }
            Error::Io(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<kaizip::Error> for Error {
    /// kaizip's name checks refuse a name or a duplicate; anything else does
    /// not come from them.
    fn from(e: kaizip::Error) -> Self {
        match e {
            kaizip::Error::Name { name, why } => Error::Name { name, why },
            kaizip::Error::Duplicate { name } => Error::Duplicate { name },
            other => Error::Io(other.to_string()),
        }
    }
}
