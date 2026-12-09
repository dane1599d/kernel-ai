//! A small, bounded scan of ACPI's AML (ACPI 6.5 chapter 20) for one Name
//! object: \_S5_, whose package gives the SLP_TYPa and SLP_TYPb values that
//! PM1 control takes to turn the machine off, or \_S3_ for later. It is not
//! an interpreter: a \_S5_ that is a method, or whose package holds anything
//! but constants, is reported as needing one.
//!
//! The scan walks the table's namespace level as AML lays it out: Scope,
//! Device, Processor, PowerResource and ThermalZone are entered; Name's data
//! is skipped by its own encoding; Method, Field, Buffer, Package, If, Else
//! and While are skipped whole by their PkgLength. So a "_S5_" inside a
//! string, a buffer or a method body is never taken for the object. If the
//! walk meets an opcode it does not know at that level, it falls back to a
//! scan for NameOp, an optional root or parent prefix, and the name, and
//! says so ([`How::Scan`]).
//!
//! Every read is checked against the table: a PkgLength past its enclosing
//! object, one of 2 to 4 bytes with its reserved bits set, a claimed table
//! length past the bytes given (4 GiB, say), a package of no elements and a
//! sleep type past 7 are each an [`Error`] or a [`Refused`] definition. Both
//! ways are linear in the table, and nesting is bounded by [`MAX_DEPTH`].
//!
//! Written from the ACPI 6.5 specification; no code was taken from ACPICA
//! or another parser.

#![no_std]
#![forbid(unsafe_code)]

/// Bytes of the table header before the AML.
pub const HEADER: usize = 36;
/// How deep Scope and its kin nest before the walk gives up.
pub const MAX_DEPTH: usize = 64;

pub const S5: [u8; 4] = *b"_S5_";
pub const S3: [u8; 4] = *b"_S3_";

/// Why a table was not scanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than its header, or not a DSDT or SSDT.
    NotAml,
    /// A header claiming more bytes than were given, or fewer than itself.
    BadLength { claimed: u64, have: usize },
}

/// Why a definition of the name gave no values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It is a method, or its value is not a package of constants: only an
    /// interpreter can say.
    NeedsInterpreter,
    /// Its PkgLength runs past what holds it.
    PastEnd,
    /// A PkgLength of 2 to 4 bytes with its reserved bits 5:4 set.
    ReservedBits,
    /// A package of no elements.
    Empty,
    /// A sleep type past 7 (SLP_TYP is 3 bits).
    TooBig(u64),
}

/// How the definition was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// By the walk of the namespace level.
    Walk,
    /// By the fallback scan for NameOp and the name.
    Scan,
}

/// The sleep type values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sleep {
    pub typ_a: u8,
    pub typ_b: u8,
}

/// What a table says of the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The first definition: its offset in the table and its values, or why
    /// it gave none.
    pub first: Option<(usize, Result<Sleep, Refused>)>,
    /// Definitions of the name seen; more than one is the firmware's
    /// mistake, and the first is kept.
    pub definitions: u32,
    pub how: How,
}

/// Scans `table`, a whole DSDT or SSDT, for the Name object `name`.
pub fn find(table: &[u8], name: [u8; 4]) -> Result<Found, Error> {
    if table.len() < HEADER || !(table.starts_with(b"DSDT") || table.starts_with(b"SSDT")) {
        return Err(Error::NotAml);
    }
    let claimed = u32::from_le_bytes([table[4], table[5], table[6], table[7]]);
    let have = table.len();
    if (claimed as usize) < HEADER || u64::from(claimed) > have as u64 {
        return Err(Error::BadLength {
            claimed: u64::from(claimed),
            have,
        });
    }
    let aml = &table[..claimed as usize];
    let mut walk = Walk {
        aml,
        name,
        first: None,
        definitions: 0,
    };
    if walk.terms(HEADER, aml.len(), 0).is_ok() {
        return Ok(Found {
            first: walk.first,
            definitions: walk.definitions,
            how: How::Walk,
        });
    }
    Ok(scan(aml, name))
}

/// The values of `name` from the first table that defines it with values:
/// the DSDT, then each SSDT in order.
pub fn sleep_type(tables: &[&[u8]], name: [u8; 4]) -> Option<Sleep> {
    tables
        .iter()
        .filter_map(|table| find(table, name).ok())
        .find_map(|found| found.first.and_then(|(_, values)| values.ok()))
}

/// The walk stopped: what it met is not something it knows at this level.
struct Stop;

struct Walk<'a> {
    aml: &'a [u8],
    name: [u8; 4],
    first: Option<(usize, Result<Sleep, Refused>)>,
    definitions: u32,
}

impl Walk<'_> {
    fn byte(&self, at: usize) -> Result<u8, Stop> {
        self.aml.get(at).copied().ok_or(Stop)
    }

    fn saw(&mut self, at: usize, values: Result<Sleep, Refused>) {
        self.definitions = self.definitions.saturating_add(1);
        if self.first.is_none() {
            self.first = Some((at, values));
        }
    }

    /// A term list from `at` to `end`.
    fn terms(&mut self, mut at: usize, end: usize, depth: usize) -> Result<(), Stop> {
        if depth > MAX_DEPTH {
            return Err(Stop);
        }
        while at < end {
            at = match self.byte(at)? {
                // Zero and Noop: padding between objects.
                0x00 | 0xA3 => at + 1,
                // Name: NameString, DataRefObject.
                0x08 => {
                    let (segment, after) = name_string(self.aml, at + 1).ok_or(Stop)?;
                    if segment == Some(self.name) {
                        let values = values(self.aml, after, end);
                        self.saw(at, values);
                    }
                    skip_data(self.aml, after, end)?
                }
                // Scope: PkgLength, NameString, terms.
                0x10 => self.enter(at, end, 0, depth)?,
                // Method: skipped whole; the name's own is noted.
                0x14 => {
                    let (body, close) = pkg_length(self.aml, at + 1, end).map_err(|_| Stop)?;
                    let (segment, _) = name_string(self.aml, body).ok_or(Stop)?;
                    if segment == Some(self.name) {
                        self.saw(at, Err(Refused::NeedsInterpreter));
                    }
                    close
                }
                // Buffer, Package, VarPackage, If, Else, While: skipped whole.
                0x11..=0x13 | 0xA0..=0xA2 => pkg_length(self.aml, at + 1, end).map_err(|_| Stop)?.1,
                // Alias: two NameStrings.
                0x06 => {
                    let (_, after) = name_string(self.aml, at + 1).ok_or(Stop)?;
                    name_string(self.aml, after).ok_or(Stop)?.1
                }
                // External: NameString, ObjectType, ArgumentCount.
                0x15 => name_string(self.aml, at + 1).ok_or(Stop)?.1 + 2,
                0x5B => match self.byte(at + 1)? {
                    // Device, ThermalZone: PkgLength, NameString, terms.
                    0x82 | 0x85 => self.enter(at + 1, end, 0, depth)?,
                    // Processor: ProcID, PblkAddr, PblkLen before its terms.
                    0x83 => self.enter(at + 1, end, 6, depth)?,
                    // PowerResource: SystemLevel, ResourceOrder.
                    0x84 => self.enter(at + 1, end, 3, depth)?,
                    // Field, IndexField, BankField: skipped whole.
                    0x81 | 0x86 | 0x87 => pkg_length(self.aml, at + 2, end).map_err(|_| Stop)?.1,
                    // Mutex: NameString, SyncFlags. Event: NameString.
                    0x01 => name_string(self.aml, at + 2).ok_or(Stop)?.1 + 1,
                    0x02 => name_string(self.aml, at + 2).ok_or(Stop)?.1,
                    // OperationRegion: NameString, space, offset, length.
                    0x80 => {
                        let (_, after) = name_string(self.aml, at + 2).ok_or(Stop)?;
                        let offset = skip_data(self.aml, after + 1, end)?;
                        skip_data(self.aml, offset, end)?
                    }
                    _ => return Err(Stop),
                },
                _ => return Err(Stop),
            };
        }
        // An object that ran past its scope is not one the walk can follow.
        if at > end { Err(Stop) } else { Ok(()) }
    }

    /// An object whose opcode ends at `op`: PkgLength, NameString, `fixed`
    /// bytes, then its terms, walked. Returns where it ends.
    fn enter(&mut self, op: usize, end: usize, fixed: usize, depth: usize) -> Result<usize, Stop> {
        let (body, close) = pkg_length(self.aml, op + 1, end).map_err(|_| Stop)?;
        let (_, after) = name_string(self.aml, body).ok_or(Stop)?;
        self.terms(after + fixed, close, depth + 1)?;
        Ok(close)
    }
}

/// A PkgLength at `at`, inside an object ending at `end`: where its contents
/// start and where the object ends.
fn pkg_length(aml: &[u8], at: usize, end: usize) -> Result<(usize, usize), Refused> {
    let lead = *aml.get(at).ok_or(Refused::PastEnd)?;
    let follow = usize::from(lead >> 6);
    let length = match follow {
        0 => usize::from(lead & 0x3F),
        _ => {
            if lead & 0x30 != 0 {
                return Err(Refused::ReservedBits);
            }
            let bytes = aml.get(at + 1..at + 1 + follow).ok_or(Refused::PastEnd)?;
            let mut length = usize::from(lead & 0x0F);
            for (i, byte) in bytes.iter().enumerate() {
                length |= usize::from(*byte) << (4 + 8 * i);
            }
            length
        }
    };
    // The length counts its own bytes.
    let close = at.checked_add(length).ok_or(Refused::PastEnd)?;
    if length < 1 + follow || close > end {
        return Err(Refused::PastEnd);
    }
    Ok((at + 1 + follow, close))
}

fn lead_char(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte == b'_'
}

fn name_char(byte: u8) -> bool {
    lead_char(byte) || byte.is_ascii_digit()
}

/// A NameString at `at`: its last segment (None for the null name) and
/// where it ends.
fn name_string(aml: &[u8], mut at: usize) -> Option<(Option<[u8; 4]>, usize)> {
    match aml.get(at)? {
        b'\\' => at += 1,
        b'^' => {
            while aml.get(at) == Some(&b'^') {
                at += 1;
            }
        }
        _ => {}
    }
    let count = match *aml.get(at)? {
        0x00 => return Some((None, at + 1)),
        0x2E => {
            at += 1;
            2
        }
        0x2F => {
            at += 2;
            usize::from(*aml.get(at - 1)?)
        }
        _ => 1,
    };
    if count == 0 {
        return Some((None, at));
    }
    let mut last = [0u8; 4];
    for _ in 0..count {
        let segment: [u8; 4] = aml.get(at..at + 4)?.try_into().ok()?;
        if !lead_char(segment[0]) || !segment[1..].iter().all(|&b| name_char(b)) {
            return None;
        }
        last = segment;
        at += 4;
    }
    Some((Some(last), at))
}

/// Skips one DataRefObject (or a constant TermArg) at `at`.
fn skip_data(aml: &[u8], at: usize, end: usize) -> Result<usize, Stop> {
    let next = match *aml.get(at).ok_or(Stop)? {
        0x00 | 0x01 | 0xFF => at + 1,
        0x0A => at + 2,
        0x0B => at + 3,
        0x0C => at + 5,
        0x0E => at + 9,
        // String: ASCII up to its NUL.
        0x0D => {
            let rest = aml.get(at + 1..end).ok_or(Stop)?;
            at + 2 + rest.iter().position(|&b| b == 0).ok_or(Stop)?
        }
        0x11..=0x13 => pkg_length(aml, at + 1, end).map_err(|_| Stop)?.1,
        // Revision.
        0x5B if aml.get(at + 1) == Some(&0x30) => at + 2,
        // A reference to another object.
        byte if lead_char(byte) || matches!(byte, b'\\' | b'^' | 0x2E | 0x2F) => {
            name_string(aml, at).ok_or(Stop)?.1
        }
        _ => return Err(Stop),
    };
    if next > end { Err(Stop) } else { Ok(next) }
}

/// One integer constant at `at`, and where it ends; None for anything else.
fn integer(aml: &[u8], at: usize, end: usize) -> Option<(u64, usize)> {
    let take = |n: usize| -> Option<u64> {
        let bytes = aml.get(at + 1..at + 1 + n).filter(|_| at + 1 + n <= end)?;
        Some(bytes.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b)))
    };
    match *aml.get(at)? {
        0x00 => Some((0, at + 1)),
        0x01 => Some((1, at + 1)),
        0xFF => Some((u64::MAX, at + 1)),
        0x0A => Some((take(1)?, at + 2)),
        0x0B => Some((take(2)?, at + 3)),
        0x0C => Some((take(4)?, at + 5)),
        0x0E => Some((take(8)?, at + 9)),
        _ => None,
    }
}

fn sleep_value(value: u64) -> Result<u8, Refused> {
    match value {
        0..=7 => Ok(value as u8),
        _ => Err(Refused::TooBig(value)),
    }
}

/// The name's value at `at`: a package whose first two elements are integer
/// constants, SLP_TYPa and SLP_TYPb. A package of one element gives both
/// from its two low bytes, as ACPICA reads it.
fn values(aml: &[u8], at: usize, end: usize) -> Result<Sleep, Refused> {
    if aml.get(at) != Some(&0x12) {
        return Err(Refused::NeedsInterpreter);
    }
    let (body, close) = pkg_length(aml, at + 1, end)?;
    let count = *aml.get(body).ok_or(Refused::PastEnd)?;
    if count == 0 || body + 1 >= close {
        return Err(Refused::Empty);
    }
    let (a, next) = integer(aml, body + 1, close).ok_or(Refused::NeedsInterpreter)?;
    if count == 1 || next >= close {
        return Ok(Sleep {
            typ_a: sleep_value(a & 0xFF)?,
            typ_b: sleep_value((a >> 8) & 0xFF)?,
        });
    }
    let (b, _) = integer(aml, next, close).ok_or(Refused::NeedsInterpreter)?;
    Ok(Sleep {
        typ_a: sleep_value(a)?,
        typ_b: sleep_value(b)?,
    })
}

/// The fallback: each place the name follows NameOp, with or without a root
/// or parent prefix, in order.
fn scan(aml: &[u8], name: [u8; 4]) -> Found {
    let mut found = Found {
        first: None,
        definitions: 0,
        how: How::Scan,
    };
    for at in HEADER + 1..aml.len().saturating_sub(3) {
        if aml[at..at + 4] != name {
            continue;
        }
        let mut op = at - 1;
        while op > HEADER && matches!(aml[op], b'\\' | b'^') {
            op -= 1;
        }
        if aml[op] != 0x08 {
            continue;
        }
        found.definitions = found.definitions.saturating_add(1);
        if found.first.is_none() {
            found.first = Some((op, values(aml, at + 4, aml.len())));
        }
    }
    found
}
