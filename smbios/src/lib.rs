//! SMBIOS (ADR 0007: reading the board tells P7 which drivers to port): the
//! entry point, the structure table it points at, and typed views of the
//! structures that say what the machine is: its firmware (type 0), system (1),
//! baseboard (2), processors (4), slots (9), memory devices (17) and onboard
//! devices (41).
//!
//! The firmware wrote these bytes and nothing here trusts them:
//!
//! - [`entry_point`] checks the anchor, the length (the 2.1 entry point is
//!   31 bytes given, whatever its length byte says), the checksum (and the
//!   2.1 entry point's intermediate one), and that the version fits the entry
//!   point: 2 or more for "_SM_" (3.x tables behind it are common, EDK2 and
//!   CSM machines among them), 3 or more for "_SM3_"
//!   ([`Error::VersionMismatch`]).
//! - [`Table::new`] takes the table as the caller mapped it. A 2.1 table's
//!   length is exact, and one longer than what was mapped is refused
//!   ([`Error::PastMapped`]); a 3.0 table's is a maximum, so the walk covers
//!   the least of it, what was mapped and [`MAX_TABLE`].
//! - [`Table::structures`] walks it: each structure's length is at least 4
//!   and inside the table, its string set ends in a double NUL inside the
//!   table, at most [`MAX_STRINGS`] strings, and at most [`MAX_STRUCTURES`]
//!   structures, type 127 counted. A 2.1 walk ends at type 127, its count or
//!   its length; a 3.0 walk must reach type 127 ([`Error::MissingEnd`]).
//!   Each step moves forward by at least six bytes, so it ends; the first
//!   error ends it.
//! - A structure's string index past its set is [`Error::BadStringIndex`],
//!   and strings come out cleaned ([`Text`]).
//!
//! The work is linear in the table: the walk reads each byte a bounded number
//! of times, and nothing allocates. [`find`] finds the entry point: in the
//! EFI configuration table, or by the legacy scan of 0xF0000 to 0xFFFFF.
//!
//! Written from DMTF DSP0134 (SMBIOS 3.7); no code was taken from another
//! parser.

#![no_std]
#![forbid(unsafe_code)]

pub mod find;
mod text;
pub mod types;

pub use text::Text;

/// The most bytes a structure table may have: far past any firmware's (a few
/// tens of KiB), and a bound on the walk.
pub const MAX_TABLE: usize = 1 << 20;
/// The most structures a walk reads, type 127 among them.
pub const MAX_STRUCTURES: usize = 4096;
/// The most strings one structure's set may hold: a string index is a byte.
pub const MAX_STRINGS: usize = 255;
/// The end-of-table structure's type.
pub const END_OF_TABLE: u8 = 127;

/// Why the entry point or the table was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Neither "_SM3_" nor "_SM_" at the start.
    BadAnchor,
    /// An entry point length shorter than its format or past the bytes given.
    BadEntryLength(u8),
    /// The entry point's bytes do not sum to 0.
    BadChecksum,
    /// The 2.1 entry point's intermediate "_DMI_" part is missing or does not
    /// sum to 0.
    BadIntermediate,
    /// A 3.0 entry point revision other than 1.
    BadEntryRevision(u8),
    /// A 2.1 entry point naming a version below 2, or a 3.0 one naming a
    /// version below 3.
    VersionMismatch { major: u8, minor: u8 },
    /// A 2.1 table is longer than the bytes the caller mapped.
    PastMapped { length: u64, mapped: usize },
    /// A structure header that does not fit in the table.
    ShortHeader { at: usize },
    /// A structure length under 4.
    BadLength { at: usize, length: u8 },
    /// A structure whose formatted area runs past the table.
    PastTable { at: usize },
    /// A string set with no double NUL before the table ends.
    Unterminated { at: usize },
    /// A string set of more than [`MAX_STRINGS`] strings.
    TooManyStrings { at: usize },
    /// More than [`MAX_STRUCTURES`] structures, type 127 counted.
    TooManyStructures,
    /// A 3.0 table ended before type 127.
    MissingEnd,
    /// A string index past the structure's set.
    BadStringIndex { kind: u8, index: u8 },
    /// A structure shorter than its type's fields need.
    ShortStructure { kind: u8, length: u8 },
    /// A typed view given a structure of another type.
    WrongType { want: u8, kind: u8 },
}

impl Error {
    /// A short text for log lines.
    pub fn text(&self) -> &'static str {
        match self {
            Error::BadAnchor => "no SMBIOS anchor",
            Error::BadEntryLength(_) => "an entry point of the wrong length",
            Error::BadChecksum => "an entry point whose checksum fails",
            Error::BadIntermediate => "a 2.1 entry point whose _DMI_ part fails",
            Error::BadEntryRevision(_) => "a 3.0 entry point of an unknown revision",
            Error::VersionMismatch { .. } => "a version its entry point cannot name",
            Error::PastMapped { .. } => "a table longer than what was mapped",
            Error::ShortHeader { .. } => "a structure header past the table",
            Error::BadLength { .. } => "a structure length under 4",
            Error::PastTable { .. } => "a structure past the table",
            Error::Unterminated { .. } => "a string set with no double NUL",
            Error::TooManyStrings { .. } => "a string set past the string limit",
            Error::TooManyStructures => "more structures than the limit",
            Error::MissingEnd => "a table with no end-of-table structure",
            Error::BadStringIndex { .. } => "a string index past its set",
            Error::ShortStructure { .. } => "a structure too short for its type",
            Error::WrongType { .. } => "a structure of another type",
        }
    }
}

/// Which entry point found the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// "_SM_": a 32-bit address, the exact length and a structure count.
    V21 { count: u16 },
    /// "_SM3_": a 64-bit address and the table's maximum length.
    V30,
}

/// A checked entry point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub format: Format,
    pub major: u8,
    pub minor: u8,
    /// The table's physical address.
    pub address: u64,
    /// The table's length: exact for 2.1, at most this for 3.0.
    pub length: u32,
}

fn sums_to_zero(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Reads the entry point at the start of `bytes`: the 3.0 one ("_SM3_",
/// 24 bytes or more) or the 2.1 one ("_SM_", 31 bytes; 30, a common
/// firmware's mistake for 2.1, is taken too).
pub fn entry_point(bytes: &[u8]) -> Result<Entry, Error> {
    if bytes.starts_with(b"_SM3_") {
        let length = *bytes.get(6).ok_or(Error::BadEntryLength(0))?;
        if length < 0x18 || usize::from(length) > bytes.len() {
            return Err(Error::BadEntryLength(length));
        }
        if !sums_to_zero(&bytes[..usize::from(length)]) {
            return Err(Error::BadChecksum);
        }
        let (major, minor) = (bytes[7], bytes[8]);
        if bytes[10] != 1 {
            return Err(Error::BadEntryRevision(bytes[10]));
        }
        if major < 3 {
            return Err(Error::VersionMismatch { major, minor });
        }
        return Ok(Entry {
            format: Format::V30,
            major,
            minor,
            address: u64_at(bytes, 16).unwrap_or(0),
            length: u32_at(bytes, 12).unwrap_or(0),
        });
    }
    if bytes.starts_with(b"_SM_") {
        let length = *bytes.get(5).ok_or(Error::BadEntryLength(0))?;
        // The structure is 31 bytes whatever the length byte says (30 is a
        // common firmware's mistake): the intermediate part runs to 0x1E.
        if !(0x1E..=0x1F).contains(&length) || bytes.len() < 0x1F {
            return Err(Error::BadEntryLength(length));
        }
        if !sums_to_zero(&bytes[..usize::from(length)]) {
            return Err(Error::BadChecksum);
        }
        if &bytes[0x10..0x15] != b"_DMI_" || !sums_to_zero(&bytes[0x10..0x1F]) {
            return Err(Error::BadIntermediate);
        }
        let (major, minor) = (bytes[6], bytes[7]);
        if major < 2 {
            return Err(Error::VersionMismatch { major, minor });
        }
        return Ok(Entry {
            format: Format::V21 {
                count: u16_at(bytes, 0x1C).unwrap_or(0),
            },
            major,
            minor,
            address: u64::from(u32_at(bytes, 0x18).unwrap_or(0)),
            length: u32::from(u16_at(bytes, 0x16).unwrap_or(0)),
        });
    }
    Err(Error::BadAnchor)
}

/// The structure table, checked against what was mapped.
#[derive(Clone, Copy, Debug)]
pub struct Table<'a> {
    bytes: &'a [u8],
    entry: Entry,
}

impl<'a> Table<'a> {
    /// The table `entry` names, in `mapped`: the bytes the caller mapped at
    /// its address. A 2.1 table's length is exact (at most 64 KiB), and it
    /// must fit whole. A 3.0 table's length is a maximum: the walk covers the
    /// least of it, what was mapped and [`MAX_TABLE`], and its end must be
    /// among that.
    pub fn new(entry: &Entry, mapped: &'a [u8]) -> Result<Self, Error> {
        let length = entry.length as usize;
        let length = match entry.format {
            Format::V21 { .. } if length > mapped.len() => {
                return Err(Error::PastMapped {
                    length: length as u64,
                    mapped: mapped.len(),
                });
            }
            Format::V21 { .. } => length,
            Format::V30 => length.min(mapped.len()).min(MAX_TABLE),
        };
        Ok(Table {
            bytes: &mapped[..length],
            entry: *entry,
        })
    }

    pub fn entry(&self) -> &Entry {
        &self.entry
    }

    /// The structures in order, up to type 127 (not yielded), each checked.
    /// The first error is the last item.
    pub fn structures(&self) -> Structures<'a> {
        Structures {
            bytes: self.bytes,
            at: 0,
            seen: 0,
            count: match self.entry.format {
                Format::V21 { count } => Some(usize::from(count)),
                Format::V30 => None,
            },
            done: false,
        }
    }

    /// Walks the whole table: the structures of type `kind`, or the walk's
    /// error.
    pub fn each(
        &self,
        kind: u8,
        mut found: impl FnMut(&Structure<'a>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for structure in self.structures() {
            let structure = structure?;
            if structure.kind == kind {
                found(&structure)?;
            }
        }
        Ok(())
    }
}

/// One structure: its formatted area and its string set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Structure<'a> {
    pub kind: u8,
    pub handle: u16,
    /// The formatted area, header included.
    pub formatted: &'a [u8],
    /// The string set, without its final NUL: strings separated by NULs.
    strings: &'a [u8],
    count: u8,
}

impl<'a> Structure<'a> {
    pub fn byte(&self, at: usize) -> Option<u8> {
        self.formatted.get(at).copied()
    }

    pub fn word(&self, at: usize) -> Option<u16> {
        u16_at(self.formatted, at)
    }

    pub fn dword(&self, at: usize) -> Option<u32> {
        u32_at(self.formatted, at)
    }

    pub fn qword(&self, at: usize) -> Option<u64> {
        u64_at(self.formatted, at)
    }

    /// Strings in the set.
    pub fn string_count(&self) -> u8 {
        self.count
    }

    /// String `index` (from 1); 0 is no string, and empty.
    pub fn string(&self, index: u8) -> Result<Text<'a>, Error> {
        if index == 0 {
            return Ok(Text::new(&[]));
        }
        self.strings
            .split(|b| *b == 0)
            .nth(usize::from(index) - 1)
            .filter(|_| index <= self.count)
            .map(Text::new)
            .ok_or(Error::BadStringIndex {
                kind: self.kind,
                index,
            })
    }

    /// The string whose index is the byte at `at`; empty when the structure
    /// is too short to have the field.
    pub fn string_at(&self, at: usize) -> Result<Text<'a>, Error> {
        match self.byte(at) {
            Some(index) => self.string(index),
            None => Ok(Text::new(&[])),
        }
    }

    /// Refuses a structure shorter than `length`.
    pub(crate) fn needs(&self, length: usize) -> Result<(), Error> {
        match self.formatted.len() >= length {
            true => Ok(()),
            false => Err(Error::ShortStructure {
                kind: self.kind,
                length: self.formatted.len() as u8,
            }),
        }
    }
}

/// The walk: see [`Table::structures`].
pub struct Structures<'a> {
    bytes: &'a [u8],
    at: usize,
    seen: usize,
    /// A 2.1 table's count: its walk ends there, or at its length.
    count: Option<usize>,
    done: bool,
}

impl<'a> Structures<'a> {
    fn step(&mut self) -> Result<Option<Structure<'a>>, Error> {
        let at = self.at;
        let ended = at >= self.bytes.len();
        match self.count {
            // A 2.1 table ends at its count or its length, type 127 or not.
            Some(count) if self.seen >= count || ended => return Ok(None),
            None if ended => return Err(Error::MissingEnd),
            _ => {}
        }
        if self.seen >= MAX_STRUCTURES {
            return Err(Error::TooManyStructures);
        }
        let Some(header) = self.bytes.get(at..at + 4) else {
            return Err(Error::ShortHeader { at });
        };
        let (kind, length) = (header[0], header[1]);
        if length < 4 {
            return Err(Error::BadLength { at, length });
        }
        let end = at + usize::from(length);
        if end > self.bytes.len() {
            return Err(Error::PastTable { at });
        }
        // The string set: strings ending in NULs, then one more NUL; an
        // empty set is two NULs.
        let rest = &self.bytes[end..];
        let mut count = 0usize;
        let mut cursor = 0;
        let close = loop {
            let Some(&first) = rest.get(cursor) else {
                return Err(Error::Unterminated { at });
            };
            if first == 0 {
                // An empty set is two NULs; after strings, one more NUL
                // ends the set. A lone NUL is neither.
                match (count, rest.get(cursor + 1)) {
                    (0, Some(0)) => break cursor + 2,
                    (0, _) => return Err(Error::Unterminated { at }),
                    (_, _) => break cursor + 1,
                }
            }
            let Some(len) = rest[cursor..].iter().position(|b| *b == 0) else {
                return Err(Error::Unterminated { at });
            };
            count += 1;
            if count > MAX_STRINGS {
                return Err(Error::TooManyStrings { at });
            }
            cursor += len + 1;
        };
        let strings = match count {
            0 => &rest[..0],
            _ => &rest[..close - 2],
        };
        self.at = end + close;
        self.seen += 1;
        if kind == END_OF_TABLE {
            return Ok(None);
        }
        Ok(Some(Structure {
            kind,
            handle: u16::from_le_bytes([header[2], header[3]]),
            formatted: &self.bytes[at..end],
            strings,
            count: count as u8,
        }))
    }
}

impl<'a> Iterator for Structures<'a> {
    type Item = Result<Structure<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.step() {
            Ok(Some(structure)) => Some(Ok(structure)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(error))
            }
        }
    }
}
